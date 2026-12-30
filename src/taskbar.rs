//! Adds and removes taskbar buttons from a thread of its own. These calls wait for Explorer, so on
//! the main thread a frozen Explorer would freeze wwm as well.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
            Threading::GetCurrentThreadId,
        },
        UI::{
            Shell::{ITaskbarList2, TaskbarList},
            WindowsAndMessaging::{
                DispatchMessageW, FindWindowW, GetMessageW, GetWindowRect, IsWindow, PeekMessageW,
                PostThreadMessageW, MSG, PM_NOREMOVE, WM_APP,
            },
        },
    },
};

use crate::win32::{is_hung, is_parked};

const TAB_ADD: u32 = WM_APP;
const TAB_REMOVE: u32 = WM_APP + 1;
const TAB_REFRESH: u32 = WM_APP + 2;
const FULLSCREEN_ON: u32 = WM_APP + 3;
const FULLSCREEN_OFF: u32 = WM_APP + 4;
const RECONNECT: u32 = WM_APP + 5;

pub struct TaskbarTabs {
    thread_id: u32,
    pending: Arc<AtomicUsize>,
}

impl TaskbarTabs {
    pub fn start() -> Option<Self> {
        let pending = Arc::new(AtomicUsize::new(0));
        let left = pending.clone();
        let (ready, started) = mpsc::channel();
        thread::spawn(move || unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); // creates the message queue
            let _ = ready.send(GetCurrentThreadId());
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let mut taskbar = connect();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if !msg.hwnd.is_invalid() || !(TAB_ADD..=RECONNECT).contains(&msg.message) {
                    DispatchMessageW(&msg);
                    continue;
                }
                if msg.message == RECONNECT {
                    taskbar = connect();
                } else if let Some(ref tb) = taskbar {
                    handle(tb, msg.message, HWND(msg.lParam.0 as *mut _));
                }
                left.fetch_sub(1, Ordering::Release);
            }
        });
        started.recv().ok().map(|thread_id| Self { thread_id, pending })
    }

    pub fn add(&self, hwnd: HWND) {
        self.post(TAB_ADD, hwnd);
    }

    pub fn remove(&self, hwnd: HWND) {
        self.post(TAB_REMOVE, hwnd);
    }

    /// Makes Windows look again at which monitor's taskbar the button belongs to
    pub fn refresh(&self, hwnd: HWND) {
        self.post(TAB_REFRESH, hwnd);
    }

    pub fn set_fullscreen(&self, hwnd: HWND, on: bool) {
        self.post(if on { FULLSCREEN_ON } else { FULLSCREEN_OFF }, hwnd);
    }

    /// Needed after Explorer restarted
    pub fn reconnect(&self) {
        self.post(RECONNECT, HWND::default());
    }

    /// Gives queued changes time to finish before the process ends, but does not insist
    pub fn drain(&self, patience: Duration) {
        let deadline = Instant::now() + patience;
        while self.pending.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn post(&self, message: u32, hwnd: HWND) {
        self.pending.fetch_add(1, Ordering::AcqRel);
        let lparam = LPARAM(hwnd.0 as isize);
        if unsafe { PostThreadMessageW(self.thread_id, message, WPARAM(0), lparam) }.is_err() {
            self.pending.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

pub fn explorer_is_hung() -> bool {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.is_ok_and(is_hung)
}

unsafe fn connect() -> Option<ITaskbarList2> {
    let tb: ITaskbarList2 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()?;
    tb.HrInit().ok()?;
    Some(tb)
}

unsafe fn handle(tb: &ITaskbarList2, message: u32, hwnd: HWND) {
    if !IsWindow(hwnd).as_bool() {
        return;
    }
    match message {
        TAB_ADD => {
            let _ = tb.AddTab(hwnd);
        }
        TAB_REMOVE => {
            let _ = tb.DeleteTab(hwnd);
        }
        FULLSCREEN_ON | FULLSCREEN_OFF => {
            let _ = tb.MarkFullscreenWindow(hwnd, message == FULLSCREEN_ON);
        }
        _ => {
            wait_until_settled(hwnd);
            let _ = tb.DeleteTab(hwnd);
            let _ = tb.AddTab(hwnd);
        }
    }
}

/// The window may still be gliding to the other monitor
unsafe fn wait_until_settled(hwnd: HWND) {
    let mut last = RECT::default();
    for _ in 0..25 {
        let mut now = RECT::default();
        if GetWindowRect(hwnd, &mut now).is_err() || (now == last && !is_parked(&now)) {
            return;
        }
        last = now;
        thread::sleep(Duration::from_millis(15));
    }
}
