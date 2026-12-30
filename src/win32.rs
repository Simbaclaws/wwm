use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use windows::{
    core::{w, PWSTR},
    Win32::{
        Foundation::{BOOL, CloseHandle, HWND, LPARAM, POINT, RECT},
        Graphics::{
            Dwm::{
                DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
            },
            Gdi::{
                EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HDC,
                HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
            },
        },
        System::{
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
                KEYEVENTF_KEYUP, VIRTUAL_KEY,
            },
            Shell::{
                SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN,
            },
            WindowsAndMessaging::{
                EnumWindows,
                GetClassNameW, GetCursorPos, GetForegroundWindow, GetShellWindow, GetWindow,
                GetWindowLongPtrW,
                GetWindowRect, GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible,
                IsZoomed, PostMessageW, RegisterWindowMessageW,
                SetForegroundWindow, SetWindowPos, ShowWindowAsync, GWL_EXSTYLE, GWL_STYLE, GW_OWNER,
                SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE,
                WM_CLOSE, WS_CAPTION, WS_CHILD, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW,
            },
        },
    },
};

use crate::taskbar::TaskbarTabs;

pub struct Win32Controller {
    tabs: Option<TaskbarTabs>,
    pub msg_taskbar_created: u32,
}

impl Win32Controller {
    pub fn new() -> Self {
        let msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        Self {
            tabs: TaskbarTabs::start(),
            msg_taskbar_created: msg,
        }
    }

    #[cfg(test)]
    pub fn without_taskbar() -> Self {
        Self { tabs: None, msg_taskbar_created: 0 }
    }

    /// Whether the visible edges of the window are (almost) exactly on `target`
    pub fn is_at(&self, hwnd: HWND, target: RECT) -> bool {
        let mut frame = RECT::default();
        let measured = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut frame as *mut _ as *mut _,
                std::mem::size_of::<RECT>() as u32,
            )
        };
        measured.is_ok()
            && (frame.left - target.left).abs() <= 1
            && (frame.top - target.top).abs() <= 1
            && (frame.right - target.right).abs() <= 1
            && (frame.bottom - target.bottom).abs() <= 1
    }

    /// Hides a window when switching AWAY from its workspace (offscreen parking + remove taskbar button).
    /// Avoids `DWMWA_CLOAK`, which returns `E_ACCESSDENIED` on cross-process windows.
    pub fn hide_window(&self, hwnd: HWND) {
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return;
            }
            // Restore before parking so Windows never saves -32000 into WINDOWPLACEMENT.rcNormalPosition
            if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                restore_window(hwnd);
            }
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err() || r.left > -10000 || r.top > -10000 {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    -32000,
                    -32000,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                );
            }
            if let Some(ref tabs) = self.tabs {
                tabs.remove(hwnd);
            }
        }
    }

    /// Restores a window when switching TO its workspace (restore taskbar button + unpark if offscreen)
    pub fn show_window_at(&self, hwnd: HWND, fallback_rect: RECT) {
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return;
            }
            if let Some(ref tabs) = self.tabs {
                tabs.add(hwnd);
            }
            if !IsIconic(hwnd).as_bool() {
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_ok() && is_parked(&r) {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        fallback_rect.left + 40,
                        fallback_rect.top + 40,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                    );
                }
            }
        }
    }

    /// Scans all visible top-level windows and rescues any stranded offscreen
    pub fn rescue_offscreen_windows(&self, primary_work_area: RECT) {
        unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let parked = &mut *(lparam.0 as *mut Vec<HWND>);
            let mut r = RECT::default();
            if IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
                && GetWindowRect(hwnd, &mut r).is_ok()
                && is_parked(&r)
            {
                parked.push(hwnd);
            }
            BOOL(1)
        }

        let mut parked: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(&mut parked as *mut _ as isize));
        }
        self.unpark(&parked, primary_work_area);
    }

    fn unpark(&self, windows: &[HWND], area: RECT) {
        for &hwnd in windows {
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    area.left + 80,
                    area.top + 80,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                );
            }
            if let Some(ref tabs) = self.tabs {
                tabs.add(hwnd);
            }
        }
    }

    /// Forces Windows Shell (`MMTaskbarMode = 2`) to re-evaluate which monitor's taskbar owns `hwnd`
    pub fn refresh_taskbar_tab(&self, hwnd: HWND) {
        if let Some(ref tabs) = self.tabs {
            tabs.refresh(hwnd);
        }
    }

    /// Re-strips taskbar buttons for hidden workspaces after explorer.exe restarts
    pub fn sync_hidden_taskbar_tabs(&self, hidden_windows: &[HWND]) {
        if let Some(ref tabs) = self.tabs {
            tabs.reconnect();
            for &hwnd in hidden_windows {
                tabs.remove(hwnd);
            }
        }
    }

    /// Tells the taskbar whether to stay behind `hwnd`
    pub fn set_fullscreen(&self, hwnd: HWND, on: bool) {
        if let Some(ref tabs) = self.tabs {
            tabs.set_fullscreen(hwnd, on);
        }
    }

    /// Call before the process ends, so that taskbar buttons are really back
    pub fn finish_taskbar_changes(&self) {
        if let Some(ref tabs) = self.tabs {
            tabs.drain(Duration::from_secs(1));
        }
    }

    /// Focuses `target`, or falls back to the desktop shell so hidden windows don't eat keystrokes
    pub fn focus_window(&self, target: Option<HWND>) {
        unsafe {
            if let Some(hwnd) = target {
                if IsWindow(hwnd).as_bool() {
                    if IsIconic(hwnd).as_bool() {
                        restore_window(hwnd);
                    }
                    take_foreground(hwnd);
                    return;
                }
            }
            let shell = GetShellWindow();
            if !shell.is_invalid() {
                take_foreground(shell);
            }
        }
    }

    /// Moves/resizes windows with invisible drop-shadow margin compensation. Nothing here waits for
    /// the other program (`SWP_ASYNCWINDOWPOS`), so a frozen one cannot freeze wwm.
    pub fn apply_layout(&self, slots: &[(HWND, RECT)]) {
        if slots.is_empty() {
            return;
        }
        unsafe {
            for &(hwnd, target_rect) in slots {
                if !IsWindow(hwnd).as_bool() {
                    continue;
                }
                if IsZoomed(hwnd).as_bool() {
                    restore_window(hwnd);
                }

                let adjusted = compensate_window_borders(hwnd, target_rect);
                let width = (adjusted.right - adjusted.left).max(50);
                let height = (adjusted.bottom - adjusted.top).max(50);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    adjusted.left,
                    adjusted.top,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                );
            }
        }
    }
}

/// Adjusts target RECT outward by the window's invisible DWM frame margin so borders sit flush
fn compensate_window_borders(hwnd: HWND, target: RECT) -> RECT {
    // An earlier move can still be in progress. The margins are only right if the window did not
    // move between the two measurements, so measure again until it holds still.
    for _ in 0..5 {
        if let Some(m) = measure_frame_margins(hwnd) {
            return RECT {
                left: target.left - m.left,
                top: target.top - m.top,
                right: target.right + m.right,
                bottom: target.bottom + m.bottom,
            };
        }
        thread::sleep(Duration::from_millis(1));
    }
    target
}

fn measure_frame_margins(hwnd: HWND) -> Option<RECT> {
    let mut before = RECT::default();
    let mut frame = RECT::default();
    let mut after = RECT::default();
    unsafe {
        GetWindowRect(hwnd, &mut before).ok()?;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut frame as *mut _ as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .ok()?;
        GetWindowRect(hwnd, &mut after).ok()?;
    }
    (before == after).then(|| RECT {
        left: frame.left - before.left,
        top: frame.top - before.top,
        right: before.right - frame.right,
        bottom: before.bottom - frame.bottom,
    })
}

/// Makes `hwnd` the active window, so that typing goes to it.
///
/// Windows refuses this unless the last input went to the program that asks. Our shortcuts are
/// swallowed by the keyboard hook, so they do not count; an input event of our own does.
fn take_foreground(hwnd: HWND) -> bool {
    for _ in 0..3 {
        unsafe {
            press_unassigned_key();
            let _ = SetForegroundWindow(hwnd);
            if GetForegroundWindow() == hwnd {
                return true;
            }
        }
        thread::sleep(Duration::from_millis(3)); // the input may not have been counted yet
    }
    false
}

/// Presses a key that means nothing to any program
pub fn press_unassigned_key() {
    const UNASSIGNED_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: UNASSIGNED_KEY, dwFlags: flags, ..Default::default() },
        },
    };
    let press = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    unsafe {
        SendInput(&press, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Un-maximizes or un-minimizes a window. Waits briefly, because its frame changes size with it,
/// but never on a window that has stopped responding.
fn restore_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        let deadline = Instant::now() + Duration::from_millis(100);
        while (IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool())
            && !is_hung(hwnd)
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(2));
        }
    }
}

pub fn is_hung(hwnd: HWND) -> bool {
    unsafe { IsHungAppWindow(hwnd).as_bool() }
}

/// True for the off-screen position where windows of inactive workspaces are kept
pub fn is_parked(rect: &RECT) -> bool {
    rect.left < -10000 || rect.top < -10000
}

/// Enumerates all active monitors and returns `(HMONITOR, work_area, full_area)`
pub fn enumerate_monitors() -> Vec<(HMONITOR, RECT, RECT)> {
    let mut monitors: Vec<(HMONITOR, RECT, RECT)> = Vec::new();

    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let list = &mut *(lparam.0 as *mut Vec<(HMONITOR, RECT, RECT)>);
            list.push((hmon, info.rcWork, info.rcMonitor));
        }
        BOOL(1)
    }

    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut monitors as *mut _ as isize));
    }
    monitors
}

/// Enumerates all currently open manageable top-level windows on startup
pub fn enumerate_existing_windows() -> Vec<HWND> {
    let mut found: Vec<HWND> = Vec::new();

    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if is_manageable_window(hwnd) {
            let list = &mut *(lparam.0 as *mut Vec<HWND>);
            list.push(hwnd);
        }
        BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut found as *mut _ as isize));
    }
    found
}

/// Strict filter to prevent tooltips, popups, taskbars, and cloaked OS apps from taking slots
pub fn is_manageable_window(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }

        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            if !owner.is_invalid() {
                return false;
            }
        }

        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;

        if (style & WS_CHILD.0) != 0 {
            return false;
        }
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 || (ex_style & WS_EX_NOACTIVATE.0) != 0 {
            return false;
        }
        if (style & WS_CAPTION.0) == 0 {
            return false;
        }

        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return false;
        }

        let class_name = get_window_class(hwnd);
        !matches!(
            class_name.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "WwmWorkspaceBar"
        )
    }
}

pub fn get_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len > 0 {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        String::new()
    }
}

pub fn get_exe_name(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);

        if ok && size > 0 {
            let full = String::from_utf16_lossy(&buf[..size as usize]);
            Path::new(&full)
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
        } else {
            None
        }
    }
}

pub fn monitor_for_window(hwnd: HWND) -> HMONITOR {
    unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
}

pub fn monitor_at_cursor() -> Option<HMONITOR> {
    let mut cursor = POINT::default();
    unsafe {
        if GetCursorPos(&mut cursor).is_ok() {
            Some(MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST))
        } else {
            None
        }
    }
}

pub fn owner_window(hwnd: HWND) -> Option<HWND> {
    let owner = unsafe { GetWindow(hwnd, GW_OWNER).ok()? };
    if owner.is_invalid() {
        None
    } else {
        Some(owner)
    }
}

pub fn foreground_window() -> Option<HWND> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        None
    } else {
        Some(hwnd)
    }
}

pub fn close_window(hwnd: HWND) {
    unsafe {
        let _ = PostMessageW(hwnd, WM_CLOSE, None, None);
    }
}

/// Detects exclusive or borderless fullscreen DirectX/Vulkan games
pub fn is_fullscreen_game(hwnd: HWND) -> bool {
    unsafe {
        if let Ok(state) = SHQueryUserNotificationState() {
            // this is about whatever is in front now, which need not be `hwnd`
            if state == QUNS_RUNNING_D3D_FULL_SCREEN && GetForegroundWindow() == hwnd {
                return true;
            }
        }

        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        if (style & WS_CAPTION.0) == 0 {
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let mut rect = RECT::default();
            if GetMonitorInfoW(hmon, &mut info).as_bool() && GetWindowRect(hwnd, &mut rect).is_ok()
            {
                let rc = info.rcMonitor;
                if rect.left <= rc.left
                    && rect.top <= rc.top
                    && rect.right >= rc.right
                    && rect.bottom >= rc.bottom
                {
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, PeekMessageW, ShowWindow, MSG, PM_REMOVE,
        SW_MAXIMIZE, SW_SHOWNOACTIVATE, WS_OVERLAPPEDWINDOW,
    };

    const TARGET: RECT = RECT { left: 100, top: 120, right: 700, bottom: 520 };

    /// Runs `act` while the window's thread is frozen. Returns how long it took, and the visible
    /// frame after the window came back to life. It is a tool window, so a window manager that is
    /// running on this PC leaves it alone.
    fn with_frozen_window(maximized: bool, x: i32, act: fn(HWND)) -> (Duration, RECT) {
        let (send_hwnd, hwnd) = mpsc::channel();
        let (thaw, thawed) = mpsc::channel::<()>();
        let owner = thread::spawn(move || unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW, w!("Static"), w!("wwm test"), WS_OVERLAPPEDWINDOW,
                x, 50, 400, 300, None, None, None, None,
            )
            .unwrap();
            let _ = ShowWindow(hwnd, if maximized { SW_MAXIMIZE } else { SW_SHOWNOACTIVATE });
            send_hwnd.send(hwnd.0 as isize).unwrap();
            // handling no messages here is what makes the window frozen
            let _ = thawed.recv_timeout(Duration::from_secs(3));

            let until = Instant::now() + Duration::from_millis(500);
            let mut msg = MSG::default();
            while Instant::now() < until {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                thread::sleep(Duration::from_millis(2));
            }
            let mut frame = RECT::default();
            DwmGetWindowAttribute(
                hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut frame as *mut _ as *mut _,
                std::mem::size_of::<RECT>() as u32,
            )
            .unwrap();
            let _ = DestroyWindow(hwnd);
            frame
        });
        let hwnd = HWND(hwnd.recv().unwrap() as *mut _);
        let start = Instant::now();
        act(hwnd);
        let took = start.elapsed();
        let _ = thaw.send(());
        (took, owner.join().unwrap())
    }

    fn controller() -> Win32Controller {
        Win32Controller::without_taskbar()
    }

    #[test]
    fn tiling_does_not_wait_for_a_frozen_window() {
        let (took, frame) =
            with_frozen_window(false, 50, |h| controller().apply_layout(&[(h, TARGET)]));
        assert!(took < Duration::from_millis(500), "waited {took:?}");
        assert_eq!(frame, TARGET);
    }

    #[test]
    fn tiling_does_not_wait_for_a_frozen_maximized_window() {
        let (took, frame) =
            with_frozen_window(true, 50, |h| controller().apply_layout(&[(h, TARGET)]));
        assert!(took < Duration::from_millis(500), "waited {took:?}");
        // measured while maximized, so it may be a few pixels off until the next layout
        assert!((frame.left - TARGET.left).abs() < 12, "{frame:?}");
        assert!((frame.top - TARGET.top).abs() < 12, "{frame:?}");
    }

    #[test]
    fn parking_does_not_wait_for_a_frozen_window() {
        let (took, frame) = with_frozen_window(false, 50, |h| controller().hide_window(h));
        assert!(took < Duration::from_millis(500), "waited {took:?}");
        assert!(is_parked(&frame), "{frame:?}");
    }

    #[test]
    fn a_parked_frozen_window_comes_back() {
        let (took, frame) =
            with_frozen_window(false, -32000, |h| controller().unpark(&[h], TARGET));
        assert!(took < Duration::from_millis(500), "waited {took:?}");
        assert!(!is_parked(&frame), "{frame:?}");
    }

    /// Takes keyboard focus for a moment and gives it back: `cargo test -- --ignored`
    #[test]
    #[ignore = "takes the keyboard focus"]
    fn focus_really_moves_to_the_window() {
        unsafe {
            let previous = GetForegroundWindow();
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW, w!("Edit"), w!(""), WS_OVERLAPPEDWINDOW,
                200, 200, 300, 200, None, None, None, None,
            )
            .unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetForegroundWindow(hwnd);
            let without = GetForegroundWindow() == hwnd;
            let with = take_foreground(hwnd);
            let restored = take_foreground(previous);
            let _ = DestroyWindow(hwnd);
            println!("plain request accepted: {without}, ours: {with}, restored: {restored}");
            assert!(with && restored);
        }
    }
}
