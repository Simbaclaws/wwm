use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::thread::{self, JoinHandle};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::Threading::{
        GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    },
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_DOWN, VK_ESCAPE, VK_F, VK_H, VK_J, VK_K, VK_L, VK_LEFT,
            VK_LSHIFT, VK_LWIN, VK_Q, VK_RETURN, VK_RIGHT, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_UP,
        },
        WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, PeekMessageW, PostMessageW, PostThreadMessageW,
            SetWindowsHookExW, UnhookWindowsHookEx, MSG, PM_NOREMOVE, WM_QUIT,
            EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
            EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED,
            EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MOVESIZEEND, KBDLLHOOKSTRUCT, OBJID_WINDOW, WH_KEYBOARD_LL,
            WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_KEYDOWN, WM_SYSKEYDOWN, WM_USER,
        },
    },
};

use crate::state::Direction;

// Custom WM_USER messages posted asynchronously from hooks to the main event loop
pub const WM_HOTKEY_SWITCH_WS: u32 = WM_USER + 1;     // wparam = ws_id (1..=9)
pub const WM_HOTKEY_MOVE_WS: u32 = WM_USER + 2;       // wparam = ws_id (1..=9)
pub const WM_HOTKEY_FOCUS_DIR: u32 = WM_USER + 3;     // wparam = Direction as usize
pub const WM_HOTKEY_SWAP_DIR: u32 = WM_USER + 4;      // wparam = Direction as usize
pub const WM_HOTKEY_MONOCLE: u32 = WM_USER + 5;       // Toggle monocle mode
pub const WM_HOTKEY_CLOSE_WIN: u32 = WM_USER + 6;     // Close focused window
pub const WM_HOTKEY_SPAWN_TERM: u32 = WM_USER + 7;    // Spawn terminal (Win + Enter)
pub const WM_HOTKEY_EXIT_WM: u32 = WM_USER + 8;       // Clean exit (Win + Shift + Esc)

pub const WM_EVENT_WIN_SHOW: u32 = WM_USER + 20;      // lparam = HWND
pub const WM_EVENT_WIN_DESTROY: u32 = WM_USER + 21;   // lparam = HWND
pub const WM_EVENT_WIN_FOCUS: u32 = WM_USER + 22;     // lparam = HWND
pub const WM_EVENT_WIN_MOVESIZE: u32 = WM_USER + 23;  // lparam = HWND
pub const WM_EVENT_TASKBAR_MOVED: u32 = WM_USER + 24; // Reposition workspace bars

/// True while a WM_EVENT_TASKBAR_MOVED is waiting, so a sliding taskbar does not queue hundreds
pub static TASKBAR_MOVE_PENDING: AtomicBool = AtomicBool::new(false);

static TARGET_HWND: Mutex<isize> = Mutex::new(0);

pub struct HookManager {
    keyboard: Option<(u32, JoinHandle<()>)>, // thread id and handle
    win_hooks: Vec<HWINEVENTHOOK>,
}

impl HookManager {
    pub fn install(main_hwnd: HWND) -> Self {
        if let Ok(mut guard) = TARGET_HWND.lock() {
            *guard = main_hwnd.0 as isize;
        }

        let keyboard = spawn_keyboard_thread();

        let mut win_hooks = Vec::new();
        let event_ranges = [
            (EVENT_OBJECT_CREATE_OR_SHOW_START(), EVENT_OBJECT_HIDE),
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];

        unsafe {
            for (min_ev, max_ev) in event_ranges {
                let h = SetWinEventHook(
                    min_ev,
                    max_ev,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                if !h.is_invalid() {
                    win_hooks.push(h);
                }
            }
        }

        Self {
            keyboard,
            win_hooks,
        }
    }

    pub fn uninstall(&mut self) {
        if let Some((id, thread)) = self.keyboard.take() {
            if unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok() {
                let _ = thread.join();
            }
        }
        unsafe {
            for h in self.win_hooks.drain(..) {
                if !h.is_invalid() {
                    let _ = UnhookWinEvent(h);
                }
            }
        }
    }
}

impl Drop for HookManager {
    fn drop(&mut self) {
        self.uninstall();
    }
}

/// The keyboard hook gets a thread that does nothing else. Windows silently removes a low level
/// hook whose thread is too slow to answer, which happens when it is busy moving windows.
fn spawn_keyboard_thread() -> Option<(u32, JoinHandle<()>)> {
    let (ready, started) = mpsc::channel();
    let thread = thread::spawn(move || unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0)
        else {
            return;
        };
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); // creates the message queue
        let _ = ready.send(GetCurrentThreadId());
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
        let _ = UnhookWindowsHookEx(hook);
    });
    started.recv().ok().map(|id| (id, thread))
}

#[inline]
const fn EVENT_OBJECT_CREATE_OR_SHOW_START() -> u32 {
    0x8000 // EVENT_OBJECT_CREATE
}

fn post_to_main(msg: u32, wparam: usize, lparam: isize) {
    if let Ok(guard) = TARGET_HWND.lock() {
        if *guard != 0 {
            let hwnd = HWND(*guard as *mut _);
            unsafe {
                let _ = PostMessageW(hwnd, msg, WPARAM(wparam), LPARAM(lparam));
            }
        }
    }
}

fn is_key_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && (wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN) {
        let kbd = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let win_held = is_key_down(VK_LWIN.0 as i32) || is_key_down(VK_RWIN.0 as i32);

        if win_held {
            let shift_held = is_key_down(VK_SHIFT.0 as i32)
                || is_key_down(VK_LSHIFT.0 as i32)
                || is_key_down(VK_RSHIFT.0 as i32);

            let vk = kbd.vkCode as u16;

            // Win + 1..9 (Switch Workspace) or Win + Shift + 1..9 (Move Window to Workspace)
            if (0x31..=0x39).contains(&vk) {
                let ws_id = (vk - 0x30) as usize;
                if shift_held {
                    post_to_main(WM_HOTKEY_MOVE_WS, ws_id, 0);
                } else {
                    post_to_main(WM_HOTKEY_SWITCH_WS, ws_id, 0);
                }
                // Swallow key so Windows doesn't trigger default taskbar pinned app shortcuts!
                return LRESULT(1);
            }

            // Spatial Navigation (Win + HJKL or Arrows) & Swapping (Win + Shift + HJKL or Arrows)
            let dir = match vk {
                x if x == VK_H.0 || x == VK_LEFT.0 => Some(Direction::Left),
                x if x == VK_J.0 || x == VK_DOWN.0 => Some(Direction::Down),
                x if x == VK_K.0 || x == VK_UP.0 => Some(Direction::Up),
                x if x == VK_L.0 || x == VK_RIGHT.0 => Some(Direction::Right),
                _ => None,
            };

            if let Some(d) = dir {
                // Note: Win+L locks Windows at kernel level unless disabled in registry,
                // so we also support Win+Arrow keys and Alt/Ctrl fallbacks if desired.
                let msg = if shift_held {
                    WM_HOTKEY_SWAP_DIR
                } else {
                    WM_HOTKEY_FOCUS_DIR
                };
                post_to_main(msg, d as usize, 0);
                return LRESULT(1);
            }

            // Win + F -> Monocle Mode
            if vk == VK_F.0 {
                post_to_main(WM_HOTKEY_MONOCLE, 0, 0);
                return LRESULT(1);
            }

            // Win + Shift + Q -> Close focused window
            if vk == VK_Q.0 && shift_held {
                post_to_main(WM_HOTKEY_CLOSE_WIN, 0, 0);
                return LRESULT(1);
            }

            // Win + Enter -> Spawn Windows Terminal
            if vk == VK_RETURN.0 {
                post_to_main(WM_HOTKEY_SPAWN_TERM, 0, 0);
                return LRESULT(1);
            }

            // Win + Shift + Esc -> Cleanly exit WM & restore all hidden windows
            if vk == VK_ESCAPE.0 && shift_held {
                post_to_main(WM_HOTKEY_EXIT_WM, 0, 0);
                return LRESULT(1);
            }
        }
    }

    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    // Strictly ignore child control events (buttons, scrollbars, tooltips) so state never corrupts
    if id_object != OBJID_WINDOW.0 || hwnd.is_invalid() {
        return;
    }

    let hwnd_val = hwnd.0 as isize;

    match event {
        EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_MINIMIZEEND => {
            post_to_main(WM_EVENT_WIN_SHOW, 0, hwnd_val);
        }
        EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_SYSTEM_MINIMIZESTART => {
            post_to_main(WM_EVENT_WIN_DESTROY, 0, hwnd_val);
        }
        EVENT_SYSTEM_FOREGROUND => {
            post_to_main(WM_EVENT_WIN_FOCUS, 0, hwnd_val);
        }
        EVENT_SYSTEM_MOVESIZEEND => {
            post_to_main(WM_EVENT_WIN_MOVESIZE, 0, hwnd_val);
        }
        EVENT_OBJECT_LOCATIONCHANGE => {
            // Only forward location changes if it's the taskbar moving/auto-hiding
            let class = crate::win32::get_window_class(hwnd);
            if (class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd")
                && !TASKBAR_MOVE_PENDING.swap(true, Ordering::AcqRel)
            {
                post_to_main(WM_EVENT_TASKBAR_MOVED, 0, hwnd_val);
            }
        }
        _ => {}
    }
}
