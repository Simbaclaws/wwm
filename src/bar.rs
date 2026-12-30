use std::sync::{mpsc, Mutex};
use std::thread;
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW,
            Ellipse, EndPaint, FillRect, GetStockObject, InvalidateRect, MonitorFromWindow,
            RoundRect, SelectObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY,
            CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_SINGLELINE,
            DT_VCENTER, FF_SWISS, FW_BOLD, HBRUSH, HFONT, HMONITOR, HPEN,
            MONITOR_DEFAULTTONEAREST, NULL_BRUSH, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID,
            TRANSPARENT,
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows,
            GetClassNameW, GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_APP,
            GetWindowRect, IsWindow, IsWindowVisible, RegisterClassW, SetWindowLongPtrW,
            SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_HWNDPARENT, HWND_TOPMOST,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND,
            WM_LBUTTONDOWN, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_POPUP,
        },
    },
};

use crate::state::WmState;

pub const WM_BAR_SWITCH_WS: u32 = windows::Win32::UI::WindowsAndMessaging::WM_USER + 101;

const BAR_CLASS_NAME: PCWSTR = w!("WwmWorkspaceBar");
const PILL_WIDTH: i32 = 28;
const PILL_GAP: i32 = 4;
const BAR_PADDING_X: i32 = 8;

#[derive(Clone)]
struct PillSnapshot {
    ws_id: usize,
    active: bool,
    window_count: usize,
    fullscreen: bool,
}

#[derive(Clone)]
struct BarWindowEntry {
    bar_hwnd: HWND,
    taskbar_hwnd: HWND,
    hmonitor: HMONITOR,
    pills: Vec<PillSnapshot>,
}

// All accesses to BAR_REGISTRY occur on the bar thread.
unsafe impl Send for BarWindowEntry {}

static BAR_REGISTRY: Mutex<Vec<BarWindowEntry>> = Mutex::new(Vec::new());
static MAIN_CONTROLLER_HWND: Mutex<isize> = Mutex::new(0);

const RUN_COMMANDS: u32 = WM_APP;

struct MonitorPills {
    covered: bool, // by a fullscreen window
    hmonitor: HMONITOR,
    pills: Vec<PillSnapshot>,
}

enum BarCommand {
    Sync(Vec<MonitorPills>),
    Raise,
    Hide(HMONITOR),
}

// HMONITOR is only a handle number, which any thread may use.
unsafe impl Send for BarCommand {}

/// The bars belong to Explorer's taskbar, which ties the thread that owns them to Explorer: if one
/// stops responding, so does the other. That is why they get a thread that does nothing else, and
/// why the methods here only leave a message for it.
pub struct TaskbarOverlayManager {
    commands: mpsc::Sender<BarCommand>,
    thread_id: u32,
}

impl TaskbarOverlayManager {
    pub fn new(main_hwnd: HWND) -> Self {
        if let Ok(mut guard) = MAIN_CONTROLLER_HWND.lock() {
            *guard = main_hwnd.0 as isize;
        }

        let (commands, received) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        thread::spawn(move || unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); // creates the message queue
            let _ = ready.send(GetCurrentThreadId());
            let mut bars = BarWindows { class_registered: false };
            bars.register_window_class();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if !msg.hwnd.is_invalid() || msg.message != RUN_COMMANDS {
                    DispatchMessageW(&msg);
                    continue;
                }
                while let Ok(command) = received.try_recv() {
                    match command {
                        BarCommand::Sync(monitors) => bars.sync(monitors),
                        BarCommand::Raise => bars.raise(),
                        BarCommand::Hide(hmon) => bars.hide(hmon),
                    }
                }
            }
        });
        Self {
            commands,
            thread_id: started.recv().unwrap_or(0),
        }
    }

    fn send(&self, command: BarCommand) {
        let _ = self.commands.send(command);
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, RUN_COMMANDS, WPARAM(0), LPARAM(0));
        }
    }

    /// Re-asserts `HWND_TOPMOST` on all overlay bars without moving, resizing, or repainting.
    pub fn raise_bars(&self) {
        self.send(BarCommand::Raise);
    }

    /// Hides the workspace bar on a monitor (e.g., when a fullscreen game is active)
    pub fn hide_bar_for_monitor(&self, hmon: HMONITOR) {
        self.send(BarCommand::Hide(hmon));
    }

    /// Shows the current workspaces on every monitor's bar
    pub fn sync_bars(&self, state: &WmState) {
        let monitors = state
            .monitors
            .iter()
            .map(|mon| MonitorPills {
                covered: state.is_fullscreen(mon.active_ws),
                hmonitor: mon.hmonitor,
                pills: state
                    .workspaces_for_monitor(mon.index)
                    .into_iter()
                    .map(|id| {
                        let ws = state.ws(id);
                        PillSnapshot {
                            ws_id: id,
                            active: mon.active_ws == id,
                            window_count: ws.windows.len(),
                            fullscreen: ws.fullscreen,
                        }
                    })
                    .collect(),
            })
            .collect();
        self.send(BarCommand::Sync(monitors));
    }
}

/// The bar windows themselves; only used on the bar thread
struct BarWindows {
    class_registered: bool,
}

impl BarWindows {
    fn register_window_class(&mut self) {
        if self.class_registered {
            return;
        }
        unsafe {
            let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(bar_wnd_proc),
                hInstance: hinstance,
                lpszClassName: BAR_CLASS_NAME,
                ..Default::default()
            };
            if RegisterClassW(&wc) != 0 {
                self.class_registered = true;
            }
        }
    }

    /// Re-asserts `HWND_TOPMOST` on all overlay bars without moving, resizing, or repainting.
    fn raise(&self) {
        if let Ok(registry) = BAR_REGISTRY.lock() {
            for entry in registry.iter() {
                unsafe {
                    if IsWindowVisible(entry.bar_hwnd).as_bool() {
                        let _ = SetWindowPos(
                            entry.bar_hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
            }
        }
    }

    /// Re-discovers all primary & secondary taskbars, owns each workspace-pill bar to its taskbar
    /// (`GWLP_HWNDPARENT`) so system flyouts cannot bury it, and repaints.
    fn sync(&mut self, monitors: Vec<MonitorPills>) {
        let taskbars = find_all_taskbars();

        let mut registry = match BAR_REGISTRY.lock() {
            Ok(g) => g,
            Err(_) => return,
        };

        // Destroy bars whose monitors are no longer attached
        registry.retain(|entry| {
            let still_exists = taskbars.iter().any(|(hmon, _, _)| *hmon == entry.hmonitor);
            if !still_exists {
                unsafe {
                    if IsWindow(entry.bar_hwnd).as_bool() {
                        let _ = DestroyWindow(entry.bar_hwnd);
                    }
                }
            }
            still_exists
        });

        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default().into() };

        for (hmon, tb_hwnd, tb_rect) in taskbars {
            let pills = match monitors.iter().find(|m| m.hmonitor == hmon) {
                Some(m) if m.covered => {
                    if let Some(entry) = registry.iter().find(|e| e.hmonitor == hmon) {
                        let _ = unsafe { ShowWindow(entry.bar_hwnd, SW_HIDE) };
                    }
                    continue;
                }
                Some(m) if !m.pills.is_empty() => m.pills.clone(),
                _ => continue,
            };

            let count = pills.len() as i32;
            let bar_width = BAR_PADDING_X * 2 + count * PILL_WIDTH + (count - 1).max(0) * PILL_GAP;
            let tb_height = (tb_rect.bottom - tb_rect.top).max(28);
            let bar_height = (tb_height - 8).max(22);

            let x = tb_rect.left + 8;
            let y = tb_rect.top + (tb_height - bar_height) / 2;

            if let Some(existing) = registry.iter_mut().find(|e| e.hmonitor == hmon) {
                unsafe {
                    if IsWindow(existing.bar_hwnd).as_bool() {
                        if existing.taskbar_hwnd != tb_hwnd {
                            SetWindowLongPtrW(
                                existing.bar_hwnd,
                                GWLP_HWNDPARENT,
                                tb_hwnd.0 as isize,
                            );
                            existing.taskbar_hwnd = tb_hwnd;
                        }
                        existing.pills = pills;
                        let _ = SetWindowPos(
                            existing.bar_hwnd,
                            HWND_TOPMOST,
                            x,
                            y,
                            bar_width,
                            bar_height,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                        let _ = InvalidateRect(existing.bar_hwnd, None, false);
                        continue;
                    }
                }
            }

            // Owned WS_POPUP window (GWLP_HWNDPARENT = taskbar_hwnd) stays above Shell_TrayWnd
            // even when Notification Center, Quick Settings, or Start Menu elevates the taskbar.
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                    BAR_CLASS_NAME,
                    w!(""),
                    WS_POPUP,
                    x,
                    y,
                    bar_width,
                    bar_height,
                    tb_hwnd,
                    None,
                    hinstance,
                    None,
                )
            };

            if let Ok(bar_hwnd) = hwnd {
                if !bar_hwnd.is_invalid() {
                    unsafe {
                        SetWindowLongPtrW(bar_hwnd, GWLP_HWNDPARENT, tb_hwnd.0 as isize);
                        let _ = SetWindowPos(
                            bar_hwnd,
                            HWND_TOPMOST,
                            x,
                            y,
                            bar_width,
                            bar_height,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                        let _ = InvalidateRect(bar_hwnd, None, false);
                    }

                    if let Some(existing) = registry.iter_mut().find(|e| e.hmonitor == hmon) {
                        existing.bar_hwnd = bar_hwnd;
                        existing.taskbar_hwnd = tb_hwnd;
                        existing.pills = pills;
                    } else {
                        registry.push(BarWindowEntry {
                            bar_hwnd,
                            taskbar_hwnd: tb_hwnd,
                            hmonitor: hmon,
                            pills,
                        });
                    }
                }
            }
        }
    }

    /// Hides the workspace bar on a monitor (e.g., when a fullscreen game is active)
    fn hide(&self, hmon: HMONITOR) {
        if let Ok(registry) = BAR_REGISTRY.lock() {
            if let Some(entry) = registry.iter().find(|e| e.hmonitor == hmon) {
                unsafe {
                    if IsWindow(entry.bar_hwnd).as_bool() {
                        let _ = ShowWindow(entry.bar_hwnd, SW_HIDE);
                    }
                }
            }
        }
    }
}

/// Discovers all visible primary (`Shell_TrayWnd`) and secondary (`Shell_SecondaryTrayWnd`) taskbars
fn find_all_taskbars() -> Vec<(HMONITOR, HWND, RECT)> {
    let mut results: Vec<(HMONITOR, HWND, RECT)> = Vec::new();

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }

        let mut class_buf = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut class_buf);
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
            if class_name == "Shell_TrayWnd" || class_name == "Shell_SecondaryTrayWnd" {
                let mut rect = RECT::default();
                if GetWindowRect(hwnd, &mut rect).is_ok() {
                    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let list = &mut *(lparam.0 as *mut Vec<(HMONITOR, HWND, RECT)>);
                    list.push((hmon, hwnd, rect));
                }
            }
        }
        BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut results as *mut _ as isize));
    }

    results.sort_by_key(|(_, _, r)| r.left);
    results
}

unsafe extern "system" fn bar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1), // Prevent flicker; WM_PAINT fills full client rect

        WM_LBUTTONDOWN => {
            let click_x = (lparam.0 & 0xFFFF) as i16 as i32;
            let mut target_ws: Option<usize> = None;

            // never wait here: this thread may already hold the lock
            if let Ok(registry) = BAR_REGISTRY.try_lock() {
                if let Some(entry) = registry.iter().find(|e| e.bar_hwnd == hwnd) {
                    for (idx, pill) in entry.pills.iter().enumerate() {
                        let left = BAR_PADDING_X + (idx as i32) * (PILL_WIDTH + PILL_GAP);
                        let right = left + PILL_WIDTH;
                        if click_x >= left && click_x <= right {
                            target_ws = Some(pill.ws_id);
                            break;
                        }
                    }
                }
            }

            if let Some(ws_id) = target_ws {
                if let Ok(main_id) = MAIN_CONTROLLER_HWND.lock() {
                    if *main_id != 0 {
                        let main_hwnd = HWND(*main_id as *mut _);
                        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                            main_hwnd,
                            WM_BAR_SWITCH_WS,
                            WPARAM(ws_id),
                            LPARAM(0),
                        );
                    }
                }
            }
            LRESULT(0)
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);

            let pills_snapshot = BAR_REGISTRY
                .try_lock()
                .ok()
                .and_then(|reg| reg.iter().find(|e| e.bar_hwnd == hwnd).map(|e| e.pills.clone()))
                .unwrap_or_default();

            let client = ps.rcPaint;
            let height = (client.bottom - client.top).max(20);

            // Dark translucent-style taskbar background (#181820)
            let bg_brush: HBRUSH = CreateSolidBrush(COLORREF(0x00201818));
            FillRect(hdc, &client, bg_brush);
            let _ = DeleteObject(bg_brush);

            let font: HFONT = CreateFontW(
                14,
                0,
                0,
                0,
                FW_BOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                CLEARTYPE_QUALITY.0 as u32,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                w!("Segoe UI"),
            );
            let old_font = SelectObject(hdc, font);
            SetBkMode(hdc, TRANSPARENT);

            // Palette (BGR format for Win32 COLORREF)
            let active_fill = CreateSolidBrush(COLORREF(0x00F5A542)); // Hyprland cyan-blue accent
            let occupied_fill = CreateSolidBrush(COLORREF(0x00362C2A)); // Subtle elevated slate
            let empty_fill = CreateSolidBrush(COLORREF(0x00241D1C)); // Muted dark pill
            let fullscreen_ring: HPEN = CreatePen(PS_SOLID, 1, COLORREF(0x0082E0FF)); // Gold border if fullscreen
            let default_pen: HPEN = CreatePen(PS_SOLID, 1, COLORREF(0x003E3331));
            let dot_brush = CreateSolidBrush(COLORREF(0x00D8D8D8));
            let active_dot_brush = CreateSolidBrush(COLORREF(0x00181820));

            for (idx, pill) in pills_snapshot.iter().enumerate() {
                let left = BAR_PADDING_X + (idx as i32) * (PILL_WIDTH + PILL_GAP);
                let top = 2;
                let right = left + PILL_WIDTH;
                let bottom = height - 2;

                let brush = if pill.active {
                    active_fill
                } else if pill.window_count > 0 {
                    occupied_fill
                } else {
                    empty_fill
                };

                let pen = if pill.fullscreen {
                    fullscreen_ring
                } else {
                    default_pen
                };
                let old_brush = SelectObject(hdc, brush);
                let old_pen = SelectObject(hdc, pen);

                let _ = RoundRect(hdc, left, top, right, bottom, 6, 6);

                SelectObject(hdc, old_brush);
                SelectObject(hdc, old_pen);

                let text_color = if pill.active {
                    COLORREF(0x00141418)
                } else if pill.window_count > 0 {
                    COLORREF(0x00F0F0F5)
                } else {
                    COLORREF(0x007A7575)
                };
                SetTextColor(hdc, text_color);

                let mut label_rect = RECT {
                    left,
                    top: top - 1,
                    right,
                    bottom: bottom - 3,
                };
                let mut text_wide: Vec<u16> = pill.ws_id.to_string().encode_utf16().collect();
                let _ = DrawTextW(
                    hdc,
                    &mut text_wide,
                    &mut label_rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );

                if pill.window_count > 0 {
                    let dots = pill.window_count.min(4) as i32;
                    let dot_size = 3;
                    let dot_gap = 2;
                    let total_dots_w = dots * dot_size + (dots - 1) * dot_gap;
                    let start_x = left + (PILL_WIDTH - total_dots_w) / 2;
                    let dot_y = bottom - 5;

                    let d_brush = if pill.active {
                        active_dot_brush
                    } else {
                        dot_brush
                    };
                    let prev_b = SelectObject(hdc, d_brush);
                    let prev_p = SelectObject(hdc, GetStockObject(NULL_BRUSH));

                    for d in 0..dots {
                        let dx = start_x + d * (dot_size + dot_gap);
                        let _ = Ellipse(hdc, dx, dot_y, dx + dot_size, dot_y + dot_size);
                    }

                    SelectObject(hdc, prev_b);
                    SelectObject(hdc, prev_p);
                }
            }

            SelectObject(hdc, old_font);
            let _ = DeleteObject(font);
            let _ = DeleteObject(active_fill);
            let _ = DeleteObject(occupied_fill);
            let _ = DeleteObject(empty_fill);
            let _ = DeleteObject(fullscreen_ring);
            let _ = DeleteObject(default_pen);
            let _ = DeleteObject(dot_brush);
            let _ = DeleteObject(active_dot_brush);

            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[allow(dead_code)]
fn _point_in_rect(pt: POINT, r: RECT) -> bool {
    pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win32::enumerate_monitors;
    use std::time::Duration;

    /// Briefly shows real bars on the taskbar: `cargo test -- --ignored`
    #[test]
    #[ignore = "draws on the taskbar"]
    fn every_taskbar_gets_a_bar() {
        let mut state = WmState::new();
        state.update_monitors(enumerate_monitors());
        let bars = TaskbarOverlayManager::new(HWND::default());
        bars.sync_bars(&state);
        thread::sleep(Duration::from_millis(500));

        let registry = BAR_REGISTRY.lock().unwrap();
        assert!(!registry.is_empty());
        assert_eq!(registry.len(), find_all_taskbars().len());
        for entry in registry.iter() {
            assert!(unsafe { IsWindowVisible(entry.bar_hwnd) }.as_bool());
            assert!(!entry.pills.is_empty());
        }
    }
}
