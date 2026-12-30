//! The one Windows setting wwm changes: on which taskbars the buttons of open windows appear
//! (`MMTaskbarMode`). It outlives wwm, so the user is asked first and the answer is remembered in
//! rules.ini.

use std::fs;
use std::path::Path;
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{ERROR_SUCCESS, LPARAM, WPARAM},
        System::Registry::{
            RegCloseKey, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
            KEY_SET_VALUE, REG_DWORD, RRF_RT_REG_DWORD,
        },
        UI::WindowsAndMessaging::{
            MessageBoxW, SendNotifyMessageW, HWND_BROADCAST, IDYES, MB_ICONQUESTION,
            MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, WM_SETTINGCHANGE,
        },
    },
};

use crate::settings;

const SETTING: &str = "ChangeTaskbarSetting";
const EXPLORER_KEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
const MODE_VALUE: PCWSTR = w!("MMTaskbarMode");
/// "Taskbar where window is open"
const PER_MONITOR: u32 = 2;

pub fn apply(rules_ini: &Path, monitor_count: usize) {
    if monitor_count < 2 || current_mode() == Some(PER_MONITOR) {
        return;
    }
    let ini = fs::read_to_string(rules_ini).unwrap_or_default();
    let allowed = saved_answer(&ini).unwrap_or_else(|| {
        let answer = ask();
        let _ = fs::write(rules_ini, settings::with(&ini, SETTING, if answer { "yes" } else { "no" }));
        answer
    });
    if allowed {
        set_per_monitor();
    }
}

fn ask() -> bool {
    let answer = unsafe {
        MessageBoxW(
            None,
            w!("wwm works best when each taskbar only shows the windows on its own monitor.\n\nMay wwm change this Windows setting for you? It stays changed after you close wwm. You can change it back under Settings > Personalization > Taskbar > Taskbar behaviors.\n\nIf you choose No, wwm still works, but every taskbar can show windows from other monitors."),
            w!("wwm"),
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
        )
    };
    answer == IDYES
}

/// Anything but a clear answer means asking again
fn saved_answer(ini: &str) -> Option<bool> {
    match settings::get(ini, SETTING)?.to_lowercase().as_str() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn current_mode() -> Option<u32> {
    let mut mode = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            EXPLORER_KEY,
            MODE_VALUE,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut mode as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS).then_some(mode)
}

fn set_per_monitor() {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, EXPLORER_KEY, 0, KEY_SET_VALUE, &mut key)
            != ERROR_SUCCESS
        {
            return;
        }
        let bytes = PER_MONITOR.to_ne_bytes();
        if RegSetValueExW(key, MODE_VALUE, 0, REG_DWORD, Some(&bytes)) == ERROR_SUCCESS {
            let _ = SendNotifyMessageW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(w!("TraySettings").as_ptr() as isize),
            );
        }
        let _ = RegCloseKey(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_until_there_is_a_clear_answer() {
        assert_eq!(saved_answer("[Settings]\nGap = 6\n"), None);
        assert_eq!(saved_answer("[Settings]\nChangeTaskbarSetting = maybe\n"), None);
        assert_eq!(saved_answer("[Settings]\nChangeTaskbarSetting = Yes\n"), Some(true));
        assert_eq!(saved_answer("[Settings]\nChangeTaskbarSetting = no\n"), Some(false));
    }
}
