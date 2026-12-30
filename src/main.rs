#![windows_subsystem = "windows"]

mod anim;
mod bar;
mod fade;
mod guard;
mod hooks;
mod settings;
mod state;
mod taskbar;
mod taskbar_setting;
mod win32;
mod win_notice;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, TryLockError};
use std::thread;
use std::time::{Duration, Instant};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE},
        },
        UI::{
            Shell::{
                Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
                NOTIFYICONDATAW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
                DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect,
                GetWindowThreadProcessId, KillTimer, LoadIconW,
                PostQuitMessage, RegisterClassW, SetForegroundWindow, SetTimer, TrackPopupMenu,
                TranslateMessage, FindWindowExW, FindWindowW, IsHungAppWindow, MessageBoxW, IDI_APPLICATION,
                MB_ICONWARNING, MB_OK, MF_STRING, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
                TPM_RETURNCMD, WM_DISPLAYCHANGE, WM_ENDSESSION, WM_QUERYENDSESSION, WM_RBUTTONUP,
                WM_TIMER, WM_USER, WNDCLASSW, WS_POPUP,
            },
        },
    },
};

use anim::{frame_received, HyprAnimator, WM_ANIM_FRAME};
use bar::{TaskbarOverlayManager, WM_BAR_SWITCH_WS};
use guard::{watch, Guard, Outcome, GUARD_ARG};
use hooks::{
    set_modifier, HookManager, Modifier, TASKBAR_MOVE_PENDING, WM_EVENT_TASKBAR_MOVED, WM_EVENT_WIN_DESTROY, WM_EVENT_WIN_FOCUS,
    WM_EVENT_WIN_MOVESIZE, WM_EVENT_WIN_SHOW, WM_HOTKEY_CLOSE_WIN, WM_HOTKEY_EXIT_WM,
    WM_HOTKEY_FOCUS_DIR, WM_HOTKEY_FULLSCREEN, WM_HOTKEY_MOVE_WS, WM_HOTKEY_SPAWN_TERM,
    WM_HOTKEY_SWAP_DIR, WM_HOTKEY_SWITCH_WS,
};
use state::{Direction, WmState};
use taskbar::explorer_is_hung;
use win32::{
    close_window, enumerate_existing_windows, enumerate_monitors, foreground_window,
    get_exe_name, is_fullscreen_game, is_hung, is_manageable_window, monitor_at_cursor, monitor_for_window,
    owner_window, Win32Controller,
};

const TIMER_WATCHDOG_ID: usize = 2;
const TIMER_EXPLORER_SYNC_ID: usize = 3;
const TIMER_RAISE_BAR_ID: usize = 4;

const WM_TRAY_ICON: u32 = WM_USER + 50;
const ID_TRAY_RELOAD: usize = 1001;
const ID_TRAY_EXIT: usize = 1002;
const TRAY_ICON_UID: u32 = 1;

struct AppRuntime {
    main_hwnd: HWND,
    state: WmState,
    win32: Win32Controller,
    bars: TaskbarOverlayManager,
    anim: HyprAnimator,
}

// RUNTIME is only accessed on the main UI thread (and the panic hook on exit).
unsafe impl Send for AppRuntime {}

static RUNTIME: Mutex<Option<AppRuntime>> = Mutex::new(None);

/// The "TaskbarCreated" message number, readable without taking the RUNTIME lock.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// Set while this (the UI) thread is working on RUNTIME.
    static BUSY: Cell<bool> = const { Cell::new(false) };
    /// Messages that arrived during that work, handled right after it.
    static DEFERRED: RefCell<VecDeque<(u32, usize, isize)>> = const { RefCell::new(VecDeque::new()) };
}

const ERROR_SHARING_VIOLATION: i32 = 32;

/// Returns `None` when another wwm is running. The file is opened without sharing, so only one
/// process can hold it, and Windows releases it when that process ends, also after a crash.
fn claim_single_instance() -> Option<Option<fs::File>> {
    let claimed = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(std::env::temp_dir().join("wwm.lock"));
    match claimed {
        Ok(file) => Some(Some(file)),
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => None,
        Err(_) => Some(None), // a broken temp folder must not stop the window manager
    }
}

/// Keeps trying for `patience`: a process that is just ending, or a guard that is bringing windows
/// back, still holds the claim for a moment.
fn wait_for_single_instance(patience: Duration) -> Option<Option<fs::File>> {
    let deadline = Instant::now() + patience;
    loop {
        let claimed = claim_single_instance();
        if claimed.is_some() || Instant::now() >= deadline {
            return claimed;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Runs in the guard process, see guard.rs.
fn run_guard(main_pid: u32) {
    let outcome = watch(std::io::stdin(), || controller_is_hung(main_pid));
    match outcome {
        Outcome::Finished => return,
        Outcome::Killed => {}
        Outcome::Frozen => end_process(main_pid),
    }
    {
        // if wwm was already started again, it brought the windows back and may have parked them anew
        let Some(_instance) = wait_for_single_instance(Duration::from_secs(2)) else {
            return;
        };
        log_line(match outcome {
            Outcome::Frozen => "wwm stopped responding and was restarted",
            _ => "wwm was ended by force; its windows were brought back",
        });
        rescue_all_windows();
    }
    if outcome == Outcome::Frozen {
        if let Ok(exe) = std::env::current_exe() {
            let _ = Command::new(exe).spawn();
        }
    }
}

fn controller_is_hung(pid: u32) -> bool {
    let mut previous = HWND::default();
    unsafe {
        while let Ok(hwnd) =
            FindWindowExW(None, previous, w!("WwmMainController"), PCWSTR::null())
        {
            let mut owner = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
            if owner == pid {
                return is_hung(hwnd);
            }
            previous = hwnd;
        }
    }
    false
}

fn end_process(pid: u32) {
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(process, 1);
            let _ = CloseHandle(process);
        }
    }
}

fn rescue_all_windows() {
    if let Some(&(_, area, _)) = enumerate_monitors().first() {
        let win32 = Win32Controller::new();
        win32.rescue_offscreen_windows(area);
        win32.finish_taskbar_changes();
    }
}

/// A second start normally ends silently; if the first one is stuck, say what to do.
fn report_if_stuck() {
    unsafe {
        if let Ok(other) = FindWindowW(w!("WwmMainController"), PCWSTR::null()) {
            if IsHungAppWindow(other).as_bool() {
                let _ = MessageBoxW(
                    None,
                    w!("wwm is already running but not responding.\nEnd the wwm.exe that is not responding in Task Manager, then start it again."),
                    w!("wwm"),
                    MB_OK | MB_ICONWARNING,
                );
            }
        }
    }
}

/// There is no console, so a crash is written next to the exe.
fn log_line(text: &str) {
    let path = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("wwm.log")))
        .unwrap_or_else(|| PathBuf::from("wwm.log"));
    if let Ok(mut file) = fs::OpenOptions::new().append(true).create(true).open(path) {
        let _ = writeln!(file, "{text}");
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some(GUARD_ARG) {
        if let Some(pid) = args.next().and_then(|pid| pid.parse().ok()) {
            run_guard(pid);
        }
        return;
    }

    // before anything touches a window: a second instance would move the first one's windows
    let Some(_instance) = wait_for_single_instance(Duration::from_secs(1)) else {
        report_if_stuck();
        return;
    };

    let rescue_only = std::env::args().any(|a| a == "--rescue");
    if rescue_only {
        rescue_all_windows();
        return;
    }

    let guard = Guard::start();

    // Install panic hook so even an unexpected panic unparks all windows before exiting
    let default_panic = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log_line(&format!("wwm stopped: {info}"));
        restore_all_on_exit();
        default_panic(info);
    }));

    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class_name: PCWSTR = w!("WwmMainController");

        let wc = WNDCLASSW {
            lpfnWndProc: Some(main_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        // Top-level 0x0 WS_POPUP window so it receives broadcast messages like TaskbarCreated
        let main_hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            w!("wwm"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )
        .expect("Failed to create WM controller window");

        let mut state = WmState::new();
        load_rules_ini(&mut state);
        state.update_monitors(enumerate_monitors());
        taskbar_setting::apply(&rules_path(), state.monitors.len());

        let win32 = Win32Controller::new();
        TASKBAR_CREATED.store(win32.msg_taskbar_created, Ordering::Relaxed);
        let primary_area = state
            .monitors
            .first()
            .map(|m| m.work_area)
            .unwrap_or(RECT {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 720,
            });
        let _ = win32.rescue_offscreen_windows(primary_area);
        let bars = TaskbarOverlayManager::new(main_hwnd);
        let mut anim = HyprAnimator::new(main_hwnd);

        // Adopt existing open windows onto their current monitor's active workspace
        for hwnd in enumerate_existing_windows() {
            if let Some(exe) = get_exe_name(hwnd) {
                if state.ignored_exes.contains(&exe) {
                    continue;
                }
                if let Some(&target_ws) = state.app_rules.get(&exe) {
                    state.add_window(hwnd, target_ws);
                    continue;
                }
            }

            let hmon = monitor_for_window(hwnd);
            let preferred_ws = state
                .monitors
                .iter()
                .find(|m| m.hmonitor == hmon)
                .map(|m| m.active_ws)
                .unwrap_or(1);
            state.add_window(hwnd, preferred_ws);
        }

        // Hide windows that landed on non-active workspaces and tile active ones
        for &hidden in &state.all_hidden_windows() {
            win32.hide_window(hidden);
        }
        tile_all_visible(&state, &win32, &mut anim, false);
        bars.sync_bars(&state);

        if let Ok(mut guard) = RUNTIME.lock() {
            *guard = Some(AppRuntime {
                main_hwnd,
                state,
                win32,
                bars,
                anim,
            });
        }

        add_tray_icon(main_hwnd);
        let _hooks = HookManager::install(main_hwnd);

        // 2-second watchdog timer to prune dead HWNDs & guarantee no window ever gets stranded
        let _ = SetTimer(main_hwnd, TIMER_WATCHDOG_ID, 2000, None);

        let mut msg = std::mem::zeroed();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        restore_all_on_exit();
        guard.dismiss();
    }
}

fn tile_all_visible(
    state: &WmState,
    win32: &Win32Controller,
    anim: &mut HyprAnimator,
    smooth: bool,
) {
    let fullscreen = state
        .monitors
        .iter()
        .filter(|mon| state.is_fullscreen(mon.active_ws))
        .flat_map(|mon| state.ws(mon.active_ws).calculate_layout(mon, state.gap))
        .map(|(hwnd, _)| hwnd)
        .collect();
    anim.set_fullscreen(fullscreen, win32);

    let mut all_slots = Vec::new();
    for mon in &state.monitors {
        let ws = state.ws(mon.active_ws);
        let slots = ws.calculate_layout(mon, state.gap);
        for &(hwnd, _) in &slots {
            let is_focused = state.focused_window == Some(hwnd);
            anim.style_window_border(hwnd, is_focused);
        }
        all_slots.extend(slots);
    }

    if smooth {
        anim.animate_layout(&all_slots);
    } else {
        anim.cancel();
        win32.apply_layout(&all_slots);
    }
}

fn work_area_for_ws(state: &WmState, ws_id: usize) -> RECT {
    let mon_idx = state.ws(ws_id).monitor_index;
    state
        .monitors
        .get(mon_idx)
        .or_else(|| state.monitors.first())
        .map(|m| m.work_area)
        .unwrap_or(RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 720,
        })
}

fn sync_workspace_visibility(rt: &AppRuntime, ws_id: usize) {
    let ws = rt.state.ws(ws_id);
    let area = work_area_for_ws(&rt.state, ws_id);
    if ws.fullscreen && !ws.windows.is_empty() {
        let active = ws
            .last_focused
            .filter(|h| ws.windows.contains(h))
            .unwrap_or(ws.windows[0]);
        for &w in &ws.windows {
            if w == active {
                rt.win32.show_window_at(w, area);
            } else {
                rt.win32.hide_window(w);
            }
        }
    } else {
        for &w in &ws.windows {
            rt.win32.show_window_at(w, area);
        }
    }
}

fn hide_replaced_active_workspaces(rt: &AppRuntime, prev_active: &[usize]) {
    for (idx, &old_ws) in prev_active.iter().enumerate() {
        if let Some(mon) = rt.state.monitors.get(idx) {
            if mon.active_ws != old_ws {
                for &w in &rt.state.ws(old_ws).windows {
                    rt.win32.hide_window(w);
                }
            }
        }
    }
}

fn build_notify_icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let icon = unsafe {
        let exe: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        // resource 1 is assets/wwm.ico, embedded by build.rs
        LoadIconW(exe, PCWSTR(1 as *const u16))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
    };
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_UID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: icon,
        ..Default::default()
    };
    let tip: Vec<u16> = "wwm (Windows Workspace Manager)".encode_utf16().collect();
    let len = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..len].copy_from_slice(&tip[..len]);
    nid
}

fn add_tray_icon(hwnd: HWND) {
    let nid = build_notify_icon_data(hwnd);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_UID,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn restore_all_on_exit() {
    // moving windows delivers messages to this thread; keep them away from the lock we hold
    let was_busy = BUSY.replace(true);
    let mut guard = match RUNTIME.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => {
            // we are stopping in the middle of a change: bring every parked window back without it
            rescue_all_windows();
            BUSY.set(was_busy);
            return;
        }
    };
    if let Some(ref mut rt) = *guard {
        for ws in &mut rt.state.workspaces {
            ws.fullscreen = false; // nothing may stay behind on top of the taskbar
        }
        for ws in &rt.state.workspaces {
            let area = work_area_for_ws(&rt.state, ws.id);
            for &hwnd in &ws.windows {
                rt.win32.show_window_at(hwnd, area);
            }
        }
        tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, false);
        remove_tray_icon(rt.main_hwnd);
        rt.win32.finish_taskbar_changes();
    }
    drop(guard);
    BUSY.set(was_busy);
}

/// Windows can call this again while an earlier call is still running: moving a window, or calling
/// the taskbar, lets waiting messages in. RUNTIME cannot be locked twice by one thread (it would
/// wait for itself forever), so those messages are queued and handled when the first call is done.
unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = TASKBAR_CREATED.load(Ordering::Relaxed);
    let ours = matches!(msg, WM_TIMER | WM_DISPLAYCHANGE | WM_ENDSESSION)
        || (WM_USER..0xC000).contains(&msg)
        || (taskbar_created != 0 && msg == taskbar_created);
    if msg == WM_QUERYENDSESSION {
        return LRESULT(1); // yes, Windows may shut down; restoring happens on WM_ENDSESSION
    }
    if !ours {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    if BUSY.get() {
        if msg != WM_TIMER {
            // timers come again by themselves
            DEFERRED.with_borrow_mut(|queue| queue.push_back((msg, wparam.0, lparam.0)));
        }
        return LRESULT(0);
    }

    BUSY.set(true);
    let result = handle_message(hwnd, msg, wparam, lparam);
    while let Some((msg, wparam, lparam)) = DEFERRED.with_borrow_mut(VecDeque::pop_front) {
        handle_message(hwnd, msg, WPARAM(wparam), LPARAM(lparam));
    }
    BUSY.set(false);
    result
}

unsafe fn handle_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Check dynamic TaskbarCreated broadcast first (Explorer crash/restart recovery)
    let is_taskbar_created = RUNTIME
        .lock()
        .ok()
        .and_then(|g| {
            g.as_ref()
                .map(|rt| rt.win32.msg_taskbar_created != 0 && msg == rt.win32.msg_taskbar_created)
        })
        .unwrap_or(false);

    if is_taskbar_created {
        if let Ok(mut guard) = RUNTIME.lock() {
            if let Some(ref mut rt) = *guard {
                let hidden = rt.state.all_hidden_windows();
                rt.win32.sync_hidden_taskbar_tabs(&hidden);
                rt.anim.repeat_fullscreen(&rt.win32);
                rt.bars.sync_bars(&rt.state);
                add_tray_icon(hwnd);
                // Re-sync 250ms later after Explorer finishes populating all tray icons
                let _ = SetTimer(hwnd, TIMER_EXPLORER_SYNC_ID, 250, None);
            }
        }
        return LRESULT(0);
    }

    match msg {
        WM_TIMER => {
            let timer_id = wparam.0;
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    match timer_id {
                        TIMER_WATCHDOG_ID => {
                            // Prune dead HWNDs, reinforce parking/DeleteTab, and self-heal stranded visible windows
                            let tracked: Vec<HWND> = rt
                                .state
                                .window_to_ws
                                .keys()
                                .map(|&k| HWND(k as *mut _))
                                .collect();
                            let mut changed = false;
                            for w in tracked {
                                if !windows::Win32::UI::WindowsAndMessaging::IsWindow(w).as_bool() {
                                    rt.state.remove_window(w);
                                    changed = true;
                                }
                            }
                            let hidden = rt.state.all_hidden_windows();
                            // a frozen program still has our last request waiting; don't pile up more
                            if !explorer_is_hung() {
                                for &w in hidden.iter().filter(|&&w| !is_hung(w)) {
                                    rt.win32.hide_window(w);
                                }
                            }
                            let mut healed = false;
                            for mon in &rt.state.monitors {
                                let ws = rt.state.ws(mon.active_ws);
                                let visible_list: Vec<HWND> = if ws.fullscreen && !ws.windows.is_empty() {
                                    let active = ws
                                        .last_focused
                                        .filter(|h| ws.windows.contains(h))
                                        .unwrap_or(ws.windows[0]);
                                    vec![active]
                                } else {
                                    ws.windows.clone()
                                };
                                for w in visible_list {
                                    if !windows::Win32::UI::WindowsAndMessaging::IsIconic(w).as_bool()
                                        && !is_hung(w)
                                    {
                                        let mut r = RECT::default();
                                        if GetWindowRect(w, &mut r).is_ok()
                                            && (r.left < -10000 || r.top < -10000)
                                        {
                                            rt.win32.show_window_at(w, mon.work_area);
                                            healed = true;
                                        }
                                    }
                                }
                            }
                            if changed || healed {
                                tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                                rt.bars.sync_bars(&rt.state);
                            } else {
                                rt.bars.raise_bars();
                            }
                        }
                        TIMER_EXPLORER_SYNC_ID => {
                            let _ = KillTimer(hwnd, TIMER_EXPLORER_SYNC_ID);
                            let hidden = rt.state.all_hidden_windows();
                            rt.win32.sync_hidden_taskbar_tabs(&hidden);
                            rt.bars.sync_bars(&rt.state);
                        }
                        TIMER_RAISE_BAR_ID => {
                            let _ = KillTimer(hwnd, TIMER_RAISE_BAR_ID);
                            rt.bars.raise_bars();
                        }
                        _ => {}
                    }
                }
            }
            LRESULT(0)
        }

        WM_ANIM_FRAME => {
            frame_received();
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    rt.anim.tick(&rt.win32);
                }
            }
            LRESULT(0)
        }

        WM_DISPLAYCHANGE | WM_EVENT_TASKBAR_MOVED => {
            if msg == WM_EVENT_TASKBAR_MOVED {
                TASKBAR_MOVE_PENDING.store(false, Ordering::Release);
            }
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    let areas = |state: &WmState| -> Vec<_> {
                        state.monitors.iter().map(|m| (m.hmonitor, m.work_area, m.full_area)).collect()
                    };
                    let before = areas(&rt.state);
                    rt.state.update_monitors(enumerate_monitors());
                    if msg == WM_EVENT_TASKBAR_MOVED && areas(&rt.state) == before {
                        // the taskbar reports far more moves than ones that change the layout
                        rt.bars.sync_bars(&rt.state);
                        return LRESULT(0);
                    }
                    for &hidden in &rt.state.all_hidden_windows() {
                        rt.win32.hide_window(hidden);
                    }
                    for mon in &rt.state.monitors {
                        for &vis in &rt.state.ws(mon.active_ws).windows {
                            rt.win32.show_window_at(vis, mon.work_area);
                        }
                    }
                    tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, false);
                    rt.bars.sync_bars(&rt.state);
                }
            }
            LRESULT(0)
        }

        WM_HOTKEY_SWITCH_WS | WM_BAR_SWITCH_WS => {
            let target_ws = wparam.0;
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    let area = work_area_for_ws(&rt.state, target_ws);
                    if !rt.state.is_workspace_visible(target_ws) {
                        rt.anim.fade_from_current(area);
                    }
                    let (to_hide, to_show, focus) = rt.state.switch_workspace(target_ws);
                    for w in to_hide {
                        rt.win32.hide_window(w);
                    }
                    for &w in &to_show {
                        rt.win32.show_window_at(w, area);
                    }

                    rt.state.focused_window = focus;
                    tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, false);
                    for &w in &to_show {
                        rt.win32.refresh_taskbar_tab(w);
                    }
                    rt.win32.focus_window(focus);
                    rt.bars.sync_bars(&rt.state);
                }
            }
            LRESULT(0)
        }

        WM_HOTKEY_MOVE_WS => {
            let target_ws = wparam.0;
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    if let Some(active) = rt.state.focused_window.or_else(foreground_window) {
                        if let Some((_src_ws, dst_ws)) =
                            rt.state.move_window_to_workspace(active, target_ws)
                        {
                            if !rt.state.is_workspace_visible(dst_ws) {
                                rt.win32.hide_window(active);
                                tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                            } else {
                                let area = work_area_for_ws(&rt.state, dst_ws);
                                rt.win32.show_window_at(active, area);
                                tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                                rt.win32.refresh_taskbar_tab(active);
                            }
                            rt.bars.sync_bars(&rt.state);
                        }
                    }
                }
            }
            LRESULT(0)
        }

        WM_HOTKEY_FOCUS_DIR => {
            let dir = match wparam.0 {
                0 => Direction::Left,
                1 => Direction::Down,
                2 => Direction::Up,
                _ => Direction::Right,
            };
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    if let Some(cur) = rt.state.focused_window.or_else(foreground_window) {
                        if let Some(next) = rt.state.find_spatial_neighbor(cur, dir) {
                            rt.state.focused_window = Some(next);
                            if let Some(&ws_id) = rt.state.window_to_ws.get(&(next.0 as isize)) {
                                rt.state.ws_mut(ws_id).last_focused = Some(next);
                            }
                            rt.win32.focus_window(Some(next));
                            rt.anim.style_window_border(cur, false);
                            rt.anim.style_window_border(next, true);
                        }
                    }
                }
            }
            LRESULT(0)
        }

        WM_HOTKEY_SWAP_DIR => {
            let dir = match wparam.0 {
                0 => Direction::Left,
                1 => Direction::Down,
                2 => Direction::Up,
                _ => Direction::Right,
            };
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    if let Some(cur) = rt.state.focused_window.or_else(foreground_window) {
                        if let Some(neighbor) = rt.state.find_neighbor_on_monitor(cur, dir) {
                            if rt.state.swap_windows(cur, neighbor) {
                                tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                                rt.win32.refresh_taskbar_tab(cur);
                                rt.win32.refresh_taskbar_tab(neighbor);
                                rt.bars.sync_bars(&rt.state);
                            }
                        } else if let Some(&src_ws) = rt.state.window_to_ws.get(&(cur.0 as isize)) {
                            let src_mon_idx = rt.state.ws(src_ws).monitor_index;
                            if let Some(dst_mon_idx) = rt.state.adjacent_monitor(src_mon_idx, dir) {
                                let prev_active: Vec<usize> =
                                    rt.state.monitors.iter().map(|m| m.active_ws).collect();
                                if let Some((_src, dst_ws)) =
                                    rt.state.move_window_to_monitor(cur, dst_mon_idx, dir)
                                {
                                    hide_replaced_active_workspaces(rt, &prev_active);
                                    sync_workspace_visibility(rt, src_ws);
                                    sync_workspace_visibility(rt, dst_ws);
                                    tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                                    rt.win32.refresh_taskbar_tab(cur);
                                    rt.win32.focus_window(Some(cur));
                                    rt.bars.sync_bars(&rt.state);
                                }
                            }
                        }
                    }
                }
            }
            LRESULT(0)
        }

        WM_HOTKEY_FULLSCREEN => {
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    if let Some(ws_id) =
                        foreground_window().and_then(|cur| rt.state.toggle_fullscreen(cur))
                    {
                        sync_workspace_visibility(rt, ws_id);
                        tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                        rt.bars.sync_bars(&rt.state);
                    }
                }
            }
            LRESULT(0)
        }

        WM_HOTKEY_CLOSE_WIN => {
            if let Ok(guard) = RUNTIME.lock() {
                if let Some(ref rt) = *guard {
                    // only the window that really has focus: with a game or dialog in front, the
                    // last window that wwm knows about is a different one
                    if let Some(cur) = foreground_window().filter(|&w| rt.state.manages(w)) {
                        close_window(cur);
                    }
                }
            }
            LRESULT(0)
        }

        WM_HOTKEY_SPAWN_TERM => {
            let _ = Command::new("wt.exe").spawn();
            LRESULT(0)
        }

        WM_TRAY_ICON => {
            if (lparam.0 as u32) == WM_RBUTTONUP {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    let _ = SetForegroundWindow(hwnd);
                    if let Ok(hmenu) = CreatePopupMenu() {
                        let _ = AppendMenuW(hmenu, MF_STRING, ID_TRAY_RELOAD, w!("Reload rules.ini"));
                        let _ = AppendMenuW(
                            hmenu,
                            MF_STRING,
                            ID_TRAY_EXIT,
                            w!("Exit wwm (Restore All Windows)"),
                        );
                        let cmd = TrackPopupMenu(
                            hmenu,
                            TPM_BOTTOMALIGN | TPM_LEFTALIGN | TPM_RETURNCMD,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            None,
                        );
                        let _ = DestroyMenu(hmenu);

                        match cmd.0 as usize {
                            ID_TRAY_RELOAD => {
                                if let Ok(mut guard) = RUNTIME.lock() {
                                    if let Some(ref mut rt) = *guard {
                                        load_rules_ini(&mut rt.state);
                                        tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                                        rt.bars.sync_bars(&rt.state);
                                    }
                                }
                            }
                            ID_TRAY_EXIT => {
                                restore_all_on_exit();
                                PostQuitMessage(0);
                            }
                            _ => {}
                        }
                    }
                }
            }
            LRESULT(0)
        }

        WM_HOTKEY_EXIT_WM | WM_ENDSESSION => {
            if msg == WM_ENDSESSION && wparam.0 == 0 {
                return LRESULT(0); // the shutdown was cancelled
            }
            restore_all_on_exit();
            PostQuitMessage(0);
            LRESULT(0)
        }

        WM_EVENT_WIN_SHOW => {
            let target = HWND(lparam.0 as *mut _);
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    // Ignore events for windows already managed by us
                    if rt.state.window_to_ws.contains_key(&(target.0 as isize)) {
                        return LRESULT(0);
                    }

                    let exe = get_exe_name(target).unwrap_or_default();
                    if rt.state.ignored_exes.contains(&exe) {
                        return LRESULT(0);
                    }

                    // Exclusive Fullscreen Game Mode protection
                    if rt.state.game_exes.contains(&exe) || is_fullscreen_game(target) {
                        let gws = rt.state.game_workspace;
                        let (_, to_show, _) = rt.state.switch_workspace(gws);
                        for w in to_show {
                            if w != target {
                                rt.win32.hide_window(w);
                            }
                        }
                        rt.bars.hide_bar_for_monitor(monitor_for_window(target));
                        rt.bars.sync_bars(&rt.state);
                        return LRESULT(0);
                    }

                    if !is_manageable_window(target) {
                        // Modal dialog auto-focus: if an owned popup appears for a parked window,
                        // bring the owner's workspace onto screen so prompts are never trapped offscreen.
                        if let Some(owner) = owner_window(target) {
                            if let Some(&owner_ws) = rt.state.window_to_ws.get(&(owner.0 as isize)) {
                                if !rt.state.is_workspace_visible(owner_ws) {
                                    let (to_hide, to_show, _) = rt.state.switch_workspace(owner_ws);
                                    for w in to_hide {
                                        rt.win32.hide_window(w);
                                    }
                                    let area = work_area_for_ws(&rt.state, owner_ws);
                                    for &w in &to_show {
                                        rt.win32.show_window_at(w, area);
                                    }
                                    rt.state.focused_window = Some(owner);
                                    tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, false);
                                    rt.bars.sync_bars(&rt.state);
                                }
                            }
                        }
                        return LRESULT(0);
                    }

                    let rule_ws = rt.state.app_rules.get(&exe).copied();
                    let cursor_ws = monitor_at_cursor().and_then(|cursor_hmon| {
                        rt.state
                            .monitors
                            .iter()
                            .find(|m| m.hmonitor == cursor_hmon)
                            .map(|m| m.active_ws)
                    });
                    let fallback_window_mon_ws = {
                        let hmon = monitor_for_window(target);
                        rt.state
                            .monitors
                            .iter()
                            .find(|m| m.hmonitor == hmon)
                            .map(|m| m.active_ws)
                            .unwrap_or(1)
                    };

                    // Priority: 1. static [Rules] -> 2. cursor monitor -> 3. window's spawn monitor
                    let preferred_ws = rule_ws
                        .or(cursor_ws)
                        .unwrap_or(fallback_window_mon_ws);

                    if let Some(landed_ws) = rt.state.add_window(target, preferred_ws) {
                        rt.state.focused_window = Some(target);
                        // Ensure all windows on the target workspace are visible if overflow switched workspaces
                        sync_workspace_visibility(rt, landed_ws);
                        tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, false);
                        rt.win32.refresh_taskbar_tab(target);
                        rt.win32.focus_window(Some(target));
                        rt.bars.sync_bars(&rt.state);
                    }
                }
            }
            LRESULT(0)
        }

        WM_EVENT_WIN_DESTROY => {
            let target = HWND(lparam.0 as *mut _);
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    if rt.state.remove_window(target).is_some() {
                        tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                        rt.bars.sync_bars(&rt.state);
                    }
                }
            }
            LRESULT(0)
        }

        WM_EVENT_WIN_FOCUS => {
            let target = HWND(lparam.0 as *mut _);
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    rt.bars.raise_bars();
                    let _ = SetTimer(hwnd, TIMER_RAISE_BAR_ID, 150, None);
                    if let Some(&ws_id) = rt.state.window_to_ws.get(&(target.0 as isize)) {
                        let prev_focused = rt.state.focused_window;
                        rt.state.focused_window = Some(target);
                        let ws = rt.state.ws_mut(ws_id);
                        let before = ws.last_focused.replace(target);
                        if ws.fullscreen && before != Some(target) {
                            // Alt+Tab to a window behind the fullscreen one: show them all again
                            ws.fullscreen = false;
                            if rt.state.is_workspace_visible(ws_id) {
                                sync_workspace_visibility(rt, ws_id);
                                tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                                rt.bars.sync_bars(&rt.state);
                            }
                        }

                        // If user clicked a background workspace window via Alt+Tab, auto-switch to it!
                        if !rt.state.is_workspace_visible(ws_id) {
                            let area = work_area_for_ws(&rt.state, ws_id);
                            rt.anim.fade_from_current(area);
                            let (to_hide, to_show, _) = rt.state.switch_workspace(ws_id);
                            for w in to_hide {
                                rt.win32.hide_window(w);
                            }
                            for &w in &to_show {
                                rt.win32.show_window_at(w, area);
                            }
                            tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, false);
                            for &w in &to_show {
                                rt.win32.refresh_taskbar_tab(w);
                            }
                            rt.bars.sync_bars(&rt.state);
                        }

                        if let Some(prev) = prev_focused {
                            if prev != target {
                                rt.anim.style_window_border(prev, false);
                            }
                        }
                        rt.anim.style_window_border(target, true);
                    }
                }
            }
            LRESULT(0)
        }

        WM_EVENT_WIN_MOVESIZE => {
            let target = HWND(lparam.0 as *mut _);
            if let Ok(mut guard) = RUNTIME.lock() {
                if let Some(ref mut rt) = *guard {
                    let mut rect = RECT::default();
                    let prev_active: Vec<usize> =
                        rt.state.monitors.iter().map(|m| m.active_ws).collect();
                    let dropped = if GetWindowRect(target, &mut rect).is_ok() {
                        let center = (
                            (rect.left + rect.right) / 2,
                            (rect.top + rect.bottom) / 2,
                        );
                        let hmon = monitor_for_window(target);
                        rt.state.handle_window_dropped(target, hmon, center)
                    } else {
                        false
                    };
                    if dropped {
                        hide_replaced_active_workspaces(rt, &prev_active);
                        if let Some(&ws_id) = rt.state.window_to_ws.get(&(target.0 as isize)) {
                            sync_workspace_visibility(rt, ws_id);
                        }
                        tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                        rt.win32.refresh_taskbar_tab(target);
                        rt.bars.sync_bars(&rt.state);
                    } else {
                        tile_all_visible(&rt.state, &rt.win32, &mut rt.anim, true);
                    }
                }
            }
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn rules_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("rules.ini")))
        .unwrap_or_else(|| PathBuf::from("rules.ini"))
}

/// Parses `rules.ini` next to `wwm.exe` (creates a default one if missing)
fn load_rules_ini(state: &mut WmState) {
    let path = rules_path();

    if !path.exists() {
        let default_ini = "[Settings]
; Key to hold for every shortcut: alt (left Alt), win or rightctrl
Modifier = alt
DefaultGameWorkspace = 5
Gap = 6

[Rules]
; Route apps on launch:
; chrome.exe = 1
; Code.exe = 4
; WindowsTerminal.exe = 4
; Discord.exe = 7
SnippingTool.exe = :ignore
";
        let _ = fs::write(&path, default_ini);
    }

    let content = match fs::read_to_string(&path) {
        Ok(c) => c,
        Err(_) => return,
    };

    state.ignored_exes.clear();
    state.game_exes.clear();
    state.app_rules.clear();
    state.gap = 6;
    state.game_workspace = 5;
    let mut modifier = Modifier::DEFAULT;

    let mut section = String::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_lowercase();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim().to_lowercase();
            let val = v.trim();

            if section == "settings" {
                match key.as_str() {
                    "defaultgameworkspace" => {
                        if let Ok(ws) = val.parse::<usize>() {
                            state.game_workspace = ws.clamp(1, 9);
                        }
                    }
                    "modifier" => modifier = Modifier::parse(val).unwrap_or(modifier),
                    "gap" => {
                        if let Ok(g) = val.parse::<i32>() {
                            state.gap = g.max(0);
                        }
                    }
                    _ => {}
                }
            } else if section == "rules" {
                if val.eq_ignore_ascii_case(":ignore") {
                    state.ignored_exes.insert(key);
                } else if let Some(ws_part) = val.strip_suffix(":game") {
                    state.game_exes.insert(key.clone());
                    if let Ok(ws) = ws_part.trim().parse::<usize>() {
                        state.app_rules.insert(key, ws.clamp(1, 9));
                    }
                } else if let Ok(ws) = val.parse::<usize>() {
                    state.app_rules.insert(key, ws.clamp(1, 9));
                }
            }
        }
    }
    set_modifier(modifier);
    if modifier == Modifier::Win {
        win_notice::show_once(&path, &content);
    }
}
