//! Tells people who choose the Win key once which Windows shortcuts they give up for it

use std::fs;
use std::path::Path;
use std::thread;
use windows::{
    core::w,
    Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
    },
};

use crate::settings;

const SHOWN: &str = "WinNoticeShown";

pub fn show_once(rules_ini: &Path, ini: &str) {
    if settings::get(ini, SHOWN).is_some() {
        return;
    }
    let _ = fs::write(rules_ini, settings::with(ini, SHOWN, "yes"));
    thread::spawn(show); // wwm keeps working while the message is open
}

fn show() {
    unsafe {
        MessageBoxW(
            None,
            w!("You chose the Win key for wwm. While wwm is running, it replaces these Windows shortcuts:\n\nWin + 1 to 9:  open apps on the taskbar\nWin + Shift + 1 to 9:  open another window of those apps\nWin + arrows:  snap windows\nWin + Shift + left / right:  move a window to another monitor\nWin + H:  voice typing\nWin + J:  Recall, on Copilot+ PCs\nWin + K:  cast to a screen\nWin + F:  Feedback Hub\n\nWin + L always locks your PC, so use Win + right arrow instead. Close a window with Win + Shift + Q.\n\nTo keep these shortcuts, set Modifier to alt or rightctrl in rules.ini."),
            w!("wwm"),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND | MB_TOPMOST,
        );
    }
}
