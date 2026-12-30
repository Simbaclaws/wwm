use std::path::Path;
use windows::{
    core::{w, PCWSTR, PWSTR},
    Win32::{
        Foundation::{BOOL, CloseHandle, ERROR_SUCCESS, HWND, LPARAM, POINT, RECT, WPARAM},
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
            Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
            Registry::{
                RegCloseKey, RegCreateKeyW, RegQueryValueExW, RegSetValueExW, HKEY,
                HKEY_CURRENT_USER, REG_DWORD, REG_VALUE_TYPE,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::{
            Shell::{
                ITaskbarList, SHQueryUserNotificationState, TaskbarList, QUNS_BUSY,
                QUNS_RUNNING_D3D_FULL_SCREEN,
            },
            WindowsAndMessaging::{
                BeginDeferWindowPos, DeferWindowPos, EndDeferWindowPos, EnumWindows,
                GetClassNameW, GetCursorPos, GetForegroundWindow, GetShellWindow, GetWindow,
                GetWindowLongPtrW,
                GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
                IsZoomed, PostMessageW, RegisterWindowMessageW, SendNotifyMessageW,
                SetForegroundWindow, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, GW_OWNER,
                HDWP, HWND_BROADCAST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE,
                WM_CLOSE, WM_SETTINGCHANGE, WS_CAPTION, WS_CHILD, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW,
            },
        },
    },
};

pub struct Win32Controller {
    pub taskbar: Option<ITaskbarList>,
    pub msg_taskbar_created: u32,
}

impl Win32Controller {
    pub fn new() -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        ensure_per_monitor_taskbar_mode();
        let mut ctrl = Self {
            taskbar: None,
            msg_taskbar_created: msg,
        };
        ctrl.reconnect_taskbar();
        ctrl
    }

    /// Re-binds ITaskbarList to explorer.exe (call on startup AND on TaskbarCreated)
    pub fn reconnect_taskbar(&mut self) {
        unsafe {
            if let Ok(tb) =
                CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
            {
                if tb.HrInit().is_ok() {
                    self.taskbar = Some(tb);
                }
            }
        }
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
                let _ = ShowWindow(hwnd, SW_RESTORE);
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
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            if let Some(ref tb) = self.taskbar {
                let _ = tb.DeleteTab(hwnd);
            }
        }
    }

    /// Restores a window when switching TO its workspace (restore taskbar button + unpark if offscreen)
    pub fn show_window_at(&self, hwnd: HWND, fallback_rect: RECT) {
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return;
            }
            if let Some(ref tb) = self.taskbar {
                let _ = tb.AddTab(hwnd);
            }
            if !IsIconic(hwnd).as_bool() {
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_ok() && (r.left < -10000 || r.top < -10000) {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        fallback_rect.left + 40,
                        fallback_rect.top + 40,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }

    /// Scans all visible top-level windows and rescues any stranded offscreen (`< -10000`)
    pub fn rescue_offscreen_windows(&self, primary_work_area: RECT) -> usize {
        struct Ctx<'a> {
            win32: &'a Win32Controller,
            area: RECT,
            rescued: usize,
        }

        unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut Ctx<'_>);
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_ok() && (r.left < -10000 || r.top < -10000) {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    ctx.area.left + 80,
                    ctx.area.top + 80,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                if let Some(ref tb) = ctx.win32.taskbar {
                    let _ = tb.AddTab(hwnd);
                }
                ctx.rescued += 1;
            }
            BOOL(1)
        }

        let mut ctx = Ctx {
            win32: self,
            area: primary_work_area,
            rescued: 0,
        };
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut _ as isize));
        }
        ctx.rescued
    }

    /// Forces Windows Shell (`MMTaskbarMode = 2`) to re-evaluate which monitor's taskbar owns `hwnd`
    /// by cycling `DeleteTab` -> `AddTab` AFTER the window has been moved onto its destination monitor.
    pub fn refresh_taskbar_tab(&self, hwnd: HWND) {
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return;
            }
            if let Some(ref tb) = self.taskbar {
                let _ = tb.DeleteTab(hwnd);
                let _ = tb.AddTab(hwnd);
            }
        }
    }

    /// Re-strips taskbar buttons for hidden workspaces after explorer.exe restarts
    pub fn sync_hidden_taskbar_tabs(&mut self, hidden_windows: &[HWND]) {
        self.reconnect_taskbar();
        if let Some(ref tb) = self.taskbar {
            unsafe {
                for &hwnd in hidden_windows {
                    if IsWindow(hwnd).as_bool() {
                        let _ = tb.DeleteTab(hwnd);
                    }
                }
            }
        }
    }

    /// Focuses `target`, or falls back to the desktop shell so hidden windows don't eat keystrokes
    pub fn focus_window(&self, target: Option<HWND>) {
        unsafe {
            if let Some(hwnd) = target {
                if IsWindow(hwnd).as_bool() {
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(hwnd);
                    return;
                }
            }
            let shell = GetShellWindow();
            if !shell.is_invalid() {
                let _ = SetForegroundWindow(shell);
            }
        }
    }

    /// Batches window moves/resizes cleanly with invisible drop-shadow margin compensation
    pub fn apply_layout(&self, slots: &[(HWND, RECT)]) {
        if slots.is_empty() {
            return;
        }
        unsafe {
            let mut hdwp: HDWP = match BeginDeferWindowPos(slots.len() as i32) {
                Ok(h) => h,
                Err(_) => return,
            };

            for &(hwnd, target_rect) in slots {
                if !IsWindow(hwnd).as_bool() {
                    continue;
                }
                if IsZoomed(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }

                let adjusted = compensate_window_borders(hwnd, target_rect);
                let width = (adjusted.right - adjusted.left).max(50);
                let height = (adjusted.bottom - adjusted.top).max(50);

                if let Ok(next_hdwp) = DeferWindowPos(
                    hdwp,
                    hwnd,
                    None,
                    adjusted.left,
                    adjusted.top,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                ) {
                    hdwp = next_hdwp;
                }
            }

            let _ = EndDeferWindowPos(hdwp);
        }
    }
}

/// Ensures Windows displays taskbar buttons only on the monitor where each window is open
/// (`HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\MMTaskbarMode = 2`).
fn ensure_per_monitor_taskbar_mode() {
    unsafe {
        let mut hkey = HKEY::default();
        let status = RegCreateKeyW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            &mut hkey,
        );
        if status != ERROR_SUCCESS {
            return;
        }

        let value_name = w!("MMTaskbarMode");
        let target: u32 = 2;
        let mut current: u32 = 0;
        let mut val_type = REG_VALUE_TYPE::default();
        let mut size = std::mem::size_of::<u32>() as u32;

        let read_status = RegQueryValueExW(
            hkey,
            value_name,
            None,
            Some(&mut val_type),
            Some(&mut current as *mut u32 as *mut u8),
            Some(&mut size),
        );

        let needs_update =
            read_status != ERROR_SUCCESS || val_type != REG_DWORD || current != target;

        if needs_update {
            let bytes = target.to_ne_bytes();
            let set_status = RegSetValueExW(hkey, value_name, 0, REG_DWORD, Some(&bytes));
            if set_status == ERROR_SUCCESS {
                let _ = SendNotifyMessageW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    WPARAM(0),
                    LPARAM(w!("TraySettings").as_ptr() as isize),
                );
            }
        }

        let _ = RegCloseKey(hkey);
    }
}

/// Adjusts target RECT outward by the window's invisible DWM frame margin so borders sit flush
fn compensate_window_borders(hwnd: HWND, target: RECT) -> RECT {
    unsafe {
        let mut win_rect = RECT::default();
        let mut frame_rect = RECT::default();

        if GetWindowRect(hwnd, &mut win_rect).is_ok()
            && DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut frame_rect as *mut _ as *mut _,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_ok()
        {
            let margin_left = frame_rect.left - win_rect.left;
            let margin_top = frame_rect.top - win_rect.top;
            let margin_right = win_rect.right - frame_rect.right;
            let margin_bottom = win_rect.bottom - frame_rect.bottom;

            return RECT {
                left: target.left - margin_left,
                top: target.top - margin_top,
                right: target.right + margin_right,
                bottom: target.bottom + margin_bottom,
            };
        }
        target
    }
}

/// Enumerates all active monitors and returns `(HMONITOR, work_area)`
pub fn enumerate_monitors() -> Vec<(HMONITOR, RECT)> {
    let mut monitors: Vec<(HMONITOR, RECT)> = Vec::new();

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
            let list = &mut *(lparam.0 as *mut Vec<(HMONITOR, RECT)>);
            list.push((hmon, info.rcWork));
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
            if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_BUSY {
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
