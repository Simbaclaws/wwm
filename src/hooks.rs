use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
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
            GetAsyncKeyState, VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_F, VK_H, VK_J, VK_K, VK_L,
            VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LWIN, VK_Q, VK_RCONTROL, VK_RETURN, VK_RIGHT,
            VK_RMENU, VK_RWIN, VK_SHIFT, VK_UP,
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
pub const WM_HOTKEY_FULLSCREEN: u32 = WM_USER + 5;       // Toggle fullscreen
pub const WM_HOTKEY_CLOSE_WIN: u32 = WM_USER + 6;     // Close focused window
pub const WM_HOTKEY_SPAWN_TERM: u32 = WM_USER + 7;    // Spawn terminal
pub const WM_HOTKEY_EXIT_WM: u32 = WM_USER + 8;       // Clean exit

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

/// The key that is held for every shortcut (`Modifier` in rules.ini)
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(u8)]
pub enum Modifier {
    LeftAlt,
    Win,
    RightCtrl,
}

impl Modifier {
    pub const DEFAULT: Self = Self::LeftAlt;

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "alt" => Some(Self::LeftAlt),
            "win" => Some(Self::Win),
            "rightctrl" => Some(Self::RightCtrl),
            _ => None,
        }
    }

    /// Held without other modifiers: Ctrl + Alt + 1, for example, belongs to somebody else.
    /// The right Alt key is left alone, because it types characters on many keyboards.
    fn is_held(self, down: impl Fn(VIRTUAL_KEY) -> bool) -> bool {
        let win = down(VK_LWIN) || down(VK_RWIN);
        let alt = down(VK_LMENU) || down(VK_RMENU);
        let ctrl = down(VK_LCONTROL) || down(VK_RCONTROL);
        match self {
            Self::LeftAlt => down(VK_LMENU) && !ctrl && !win,
            Self::Win => win && !ctrl && !alt,
            Self::RightCtrl => down(VK_RCONTROL) && !alt && !win,
        }
    }
}

static MODIFIER: AtomicU8 = AtomicU8::new(Modifier::DEFAULT as u8);

pub fn set_modifier(modifier: Modifier) {
    MODIFIER.store(modifier as u8, Ordering::Relaxed);
}

fn current_modifier() -> Modifier {
    match MODIFIER.load(Ordering::Relaxed) {
        m if m == Modifier::Win as u8 => Modifier::Win,
        m if m == Modifier::RightCtrl as u8 => Modifier::RightCtrl,
        _ => Modifier::LeftAlt,
    }
}

/// What the main window is told when `key` is pressed together with the modifier
fn shortcut_message(key: VIRTUAL_KEY, shift: bool, modifier: Modifier) -> Option<(u32, usize)> {
    if (0x31..=0x39).contains(&key.0) {
        let ws_id = (key.0 - 0x30) as usize;
        return Some((if shift { WM_HOTKEY_MOVE_WS } else { WM_HOTKEY_SWITCH_WS }, ws_id));
    }

    // Win + L never gets here: Windows locks the PC before any program sees it
    let dir = match key {
        VK_H | VK_LEFT => Some(Direction::Left),
        VK_J | VK_DOWN => Some(Direction::Down),
        VK_K | VK_UP => Some(Direction::Up),
        VK_L | VK_RIGHT => Some(Direction::Right),
        _ => None,
    };
    if let Some(dir) = dir {
        let msg = if shift { WM_HOTKEY_SWAP_DIR } else { WM_HOTKEY_FOCUS_DIR };
        return Some((msg, dir as usize));
    }

    match key {
        VK_F => Some((WM_HOTKEY_FULLSCREEN, 0)),
        VK_RETURN => Some((WM_HOTKEY_SPAWN_TERM, 0)),
        // Win + Q belongs to Windows
        VK_Q if shift || modifier != Modifier::Win => Some((WM_HOTKEY_CLOSE_WIN, 0)),
        VK_ESCAPE if shift => Some((WM_HOTKEY_EXIT_WM, 0)),
        _ => None,
    }
}

fn is_key_down(key: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(key.0 as i32) as u16 & 0x8000) != 0 }
}

/// Keys of which the press was kept from other programs, so the release must be as well
static CAUGHT: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 {
        let kbd = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let key = VIRTUAL_KEY(kbd.vkCode as u16);
        if let Some(caught) = CAUGHT.get(kbd.vkCode as usize) {
            if matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
                let modifier = current_modifier();
                if modifier.is_held(is_key_down) {
                    if let Some((msg, value)) =
                        shortcut_message(key, is_key_down(VK_SHIFT), modifier)
                    {
                        let repeated = caught.swap(true, Ordering::Relaxed);
                        // holding the key down must not close every window one by one
                        let repeats = matches!(msg, WM_HOTKEY_FOCUS_DIR | WM_HOTKEY_SWAP_DIR);
                        if !repeated && modifier != Modifier::RightCtrl {
                            // other programs only see the modifier go down and up, which opens the
                            // Start menu (Win) or a menu bar (Alt) unless something is in between
                            crate::win32::press_unassigned_key();
                        }
                        if !repeated || repeats {
                            post_to_main(msg, value, 0);
                        }
                        return LRESULT(1);
                    }
                }
            } else if caught.swap(false, Ordering::Relaxed) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::core::w;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VK_7,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, PM_REMOVE, WINDOW_STYLE,
    };

    fn held(modifier: Modifier, keys: &[VIRTUAL_KEY]) -> bool {
        modifier.is_held(|key| keys.contains(&key))
    }

    #[test]
    fn only_the_chosen_key_counts() {
        assert!(held(Modifier::LeftAlt, &[VK_LMENU]));
        assert!(!held(Modifier::LeftAlt, &[VK_RMENU]));
        assert!(!held(Modifier::LeftAlt, &[VK_LCONTROL, VK_RMENU])); // AltGr
        assert!(held(Modifier::RightCtrl, &[VK_RCONTROL]));
        assert!(!held(Modifier::RightCtrl, &[VK_LCONTROL]));
        assert!(held(Modifier::Win, &[VK_RWIN]));
        assert!(!held(Modifier::Win, &[VK_LMENU]));
    }

    #[test]
    fn combinations_with_other_modifiers_are_left_alone() {
        assert!(!held(Modifier::LeftAlt, &[VK_LMENU, VK_LCONTROL]));
        assert!(!held(Modifier::Win, &[VK_LWIN, VK_LCONTROL])); // virtual desktops
        assert!(!held(Modifier::RightCtrl, &[VK_RCONTROL, VK_LMENU]));
    }

    #[test]
    fn q_closes_except_where_windows_uses_it() {
        let close = Some((WM_HOTKEY_CLOSE_WIN, 0));
        assert_eq!(shortcut_message(VK_Q, false, Modifier::LeftAlt), close);
        assert_eq!(shortcut_message(VK_Q, false, Modifier::RightCtrl), close);
        assert_eq!(shortcut_message(VK_Q, false, Modifier::Win), None);
        assert_eq!(shortcut_message(VK_Q, true, Modifier::Win), close);
    }

    #[test]
    fn reads_the_setting() {
        assert_eq!(Modifier::parse(" RightCtrl "), Some(Modifier::RightCtrl));
        assert_eq!(Modifier::parse("alt"), Some(Modifier::LeftAlt));
        assert_eq!(Modifier::parse("win"), Some(Modifier::Win));
        assert_eq!(Modifier::parse("capslock"), None);
    }

    /// Really presses the modifier with 7, held down for a while: `cargo test -- --ignored`
    #[test]
    #[ignore = "presses keys"]
    fn real_key_presses_are_caught_once() {
        unsafe fn send(key: VIRTUAL_KEY, up: bool) {
            let mut flags = KEYBD_EVENT_FLAGS(0);
            if key == VK_RCONTROL {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if up {
                flags |= KEYEVENTF_KEYUP;
            }
            let input = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: flags, ..Default::default() } },
            };
            SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
            thread::sleep(Duration::from_millis(20));
        }

        unsafe {
            let hwnd = CreateWindowExW(
                Default::default(), w!("Static"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0,
                HWND_MESSAGE, None, None, None,
            )
            .unwrap();
            *TARGET_HWND.lock().unwrap() = hwnd.0 as isize;
            let (id, hook) = spawn_keyboard_thread().unwrap();

            for (modifier, key) in [(Modifier::RightCtrl, VK_RCONTROL), (Modifier::LeftAlt, VK_LMENU)] {
                set_modifier(modifier);
                send(key, false);
                for _ in 0..3 {
                    send(VK_7, false);
                }
                send(VK_7, true);
                send(key, true);

                let mut got = Vec::new();
                let until = Instant::now() + Duration::from_millis(100);
                let mut msg = MSG::default();
                while Instant::now() < until {
                    while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE).as_bool() {
                        got.push((msg.message, msg.wParam.0));
                    }
                }
                assert_eq!(got, [(WM_HOTKEY_SWITCH_WS, 7)], "{modifier:?}");
                assert!(!is_key_down(VK_7) && !is_key_down(key));
            }

            let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
            hook.join().unwrap();
            let _ = DestroyWindow(hwnd);
        }
    }
}
