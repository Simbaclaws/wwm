//! Crossfade between workspaces. A window with a live picture of the old workspace is put on top,
//! the real windows are switched underneath it at once, and then the picture fades out. No other
//! program's window is changed for it, and the new workspace can be used immediately.

use std::sync::Once;
use std::time::{Duration, Instant};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{BOOL, COLORREF, HINSTANCE, HWND, LPARAM, RECT, SIZE},
        Graphics::{
            Dwm::{
                DwmGetWindowAttribute, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail,
                DwmUnregisterThumbnail, DwmUpdateThumbnailProperties, DWMWA_CLOAKED,
                DWMWA_EXTENDED_FRAME_BOUNDS, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_RECTDESTINATION,
                DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
            },
            Gdi::IntersectRect,
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentProcessId},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, FindWindowW,
            GetClassNameW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
            RegisterClassW, SetLayeredWindowAttributes, SetWindowPos, HWND_TOPMOST, LWA_ALPHA,
            SWP_NOACTIVATE, SWP_SHOWWINDOW, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};

const FADE_DURATION: Duration = Duration::from_millis(160);
const CLASS_NAME: PCWSTR = w!("WwmWorkspaceFade");

pub struct Fade {
    hwnd: HWND,
    pictures: Vec<isize>,
    area: RECT,
    start: Instant,
}

impl Fade {
    /// Call this before the windows are switched. Without a picture of the desktop the old
    /// workspace would turn black, so then there is no fade.
    pub fn begin(area: RECT) -> Option<Self> {
        unsafe {
            let desktop = FindWindowW(w!("Progman"), PCWSTR::null()).ok()?;
            let mut fade = Self {
                hwnd: create_window(area)?,
                pictures: Vec::new(),
                area,
                start: Instant::now(),
            };
            if !fade.add_picture(desktop) {
                return None;
            }
            for hwnd in windows_on_screen(area).into_iter().rev() {
                fade.add_picture(hwnd); // from the back to the front
            }
            SetLayeredWindowAttributes(fade.hwnd, COLORREF(0), 255, LWA_ALPHA).ok()?;
            SetWindowPos(
                fade.hwnd,
                HWND_TOPMOST,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .ok()?;
            fade.start = Instant::now();
            Some(fade)
        }
    }

    pub fn covers(&self, area: RECT) -> bool {
        self.area == area
    }

    /// Returns false when the fade is finished
    pub fn tick(&self) -> bool {
        let t = self.start.elapsed().as_secs_f32() / FADE_DURATION.as_secs_f32();
        if t >= 1.0 {
            return false;
        }
        self.set_opacity((1.0 - t).powi(3));
        true
    }

    fn set_opacity(&self, opacity: f32) {
        let alpha = (opacity * 255.0) as u8;
        unsafe {
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
        }
    }

    unsafe fn add_picture(&mut self, source: HWND) -> bool {
        let Ok(picture) = DwmRegisterThumbnail(self.hwnd, source) else {
            return false;
        };
        self.pictures.push(picture); // unregistered on drop

        let Some(bounds) = pictured_bounds(picture, source) else {
            return false;
        };
        let mut visible = RECT::default();
        if !IntersectRect(&mut visible, &bounds, &self.area).as_bool() {
            return false;
        }
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE,
            rcDestination: relative_to(visible, self.area),
            rcSource: relative_to(visible, bounds),
            fVisible: true.into(),
            ..Default::default()
        };
        DwmUpdateThumbnailProperties(picture, &properties).is_ok()
    }
}

impl Drop for Fade {
    fn drop(&mut self) {
        unsafe {
            for &picture in &self.pictures {
                let _ = DwmUnregisterThumbnail(picture);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn relative_to(rect: RECT, origin: RECT) -> RECT {
    RECT {
        left: rect.left - origin.left,
        top: rect.top - origin.top,
        right: rect.right - origin.left,
        bottom: rect.bottom - origin.top,
    }
}

/// The part of the screen that a picture of `source` shows: with or without its invisible border
unsafe fn pictured_bounds(picture: isize, source: HWND) -> Option<RECT> {
    let SIZE { cx, .. } = DwmQueryThumbnailSourceSize(picture).ok()?;
    let mut window = RECT::default();
    GetWindowRect(source, &mut window).ok()?;
    let mut frame = RECT::default();
    let has_frame = DwmGetWindowAttribute(
        source,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut frame as *mut _ as *mut _,
        std::mem::size_of::<RECT>() as u32,
    )
    .is_ok();
    let off_by = |r: &RECT| (r.right - r.left - cx).abs();
    Some(if has_frame && off_by(&frame) < off_by(&window) { frame } else { window })
}

unsafe fn create_window(area: RECT) -> Option<HWND> {
    static REGISTER: Once = Once::new();
    let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
    REGISTER.call_once(|| {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: hinstance,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        });
    });
    CreateWindowExW(
        // clicks go straight through it
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        CLASS_NAME,
        w!(""),
        WS_POPUP,
        area.left,
        area.top,
        area.right - area.left,
        area.bottom - area.top,
        None,
        None,
        hinstance,
        None,
    )
    .ok()
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Other programs' windows that can be seen in `area`, front to back
fn windows_on_screen(area: RECT) -> Vec<HWND> {
    struct Search {
        area: RECT,
        found: Vec<HWND>,
    }

    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam.0 as *mut Search);
        let mut rect = RECT::default();
        let mut overlap = RECT::default();
        if !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || GetWindowRect(hwnd, &mut rect).is_err()
            || !IntersectRect(&mut overlap, &rect, &search.area).as_bool()
        {
            return BOOL(1);
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut _,
            std::mem::size_of::<u32>() as u32,
        );
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        let desktop = matches!(class.as_str(), "Progman" | "WorkerW");
        if cloaked == 0 && !desktop && (pid != GetCurrentProcessId() || cfg!(test)) {
            search.found.push(hwnd);
        }
        BOOL(1)
    }

    let mut search = Search { area, found: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut search as *mut _ as isize));
    }
    search.found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::sleep;
    use windows::Win32::Graphics::Dwm::DwmFlush;
    use windows::Win32::Graphics::Gdi::{
        CreateSolidBrush, FillRect, GetDC, GetPixel, ReleaseDC,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, MSG, PM_REMOVE, SWP_NOSIZE, SWP_NOZORDER,
    };

    const AREA: RECT = RECT { left: 300, top: 300, right: 700, bottom: 600 };

    fn settle() {
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..6 {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                let _ = DwmFlush();
                sleep(Duration::from_millis(10));
            }
        }
    }

    fn colored_window(color: u32, rect: RECT) -> HWND {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST, w!("Static"), w!(""), WS_POPUP,
                rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top,
                None, None, None, None,
            )
            .unwrap();
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, rect.left, rect.top, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            settle();
            let dc = GetDC(hwnd);
            FillRect(dc, &relative_to(rect, rect), CreateSolidBrush(COLORREF(color)));
            ReleaseDC(hwnd, dc);
            settle();
            hwnd
        }
    }

    /// Red, green and blue on the screen
    fn pixel(x: i32, y: i32) -> [i32; 3] {
        unsafe {
            let dc = GetDC(None);
            let c = GetPixel(dc, x, y).0 as i32;
            ReleaseDC(None, dc);
            [c & 255, (c >> 8) & 255, (c >> 16) & 255]
        }
    }

    fn close(a: [i32; 3], b: [i32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 6)
    }

    /// Shows two small colored windows for a moment: `cargo test -- --ignored`
    #[test]
    #[ignore = "draws on the screen"]
    fn the_old_workspace_fades_into_the_new_one() {
        unsafe {
            // old: red on the left, green on the right. new: blue everywhere.
            let half = (AREA.left + AREA.right) / 2;
            let red = colored_window(0x0000FF, RECT { right: half, ..AREA });
            let green = colored_window(0x00FF00, RECT { left: half, ..AREA });
            let (l, r, y) = (AREA.left + 60, half + 60, 450);
            assert!(close(pixel(l, y), [255, 0, 0]), "setup {:?}", pixel(l, y));

            let begun = Instant::now();
            let fade = Fade::begin(AREA).expect("no fade");
            let took = begun.elapsed();
            for old in [red, green] {
                let _ = SetWindowPos(old, None, -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            let blue = colored_window(0xFF0000, AREA);
            let _ = SetWindowPos(fade.hwnd, HWND_TOPMOST, AREA.left, AREA.top, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            settle();
            let start = (pixel(l, y), pixel(r, y));
            fade.set_opacity(0.5);
            settle();
            let middle = (pixel(l, y), pixel(r, y));
            std::thread::sleep(FADE_DURATION);
            let ended = !fade.tick();
            drop(fade);
            settle();
            let end = (pixel(l, y), pixel(r, y));

            let _ = DestroyWindow(red);
            let _ = DestroyWindow(green);
            let _ = DestroyWindow(blue);
            println!("begin took {took:?}\nstart {start:?}\nmiddle {middle:?}\nend {end:?}");
            assert!(took < Duration::from_millis(30), "{took:?}");
            assert!(close(start.0, [255, 0, 0]) && close(start.1, [0, 255, 0]));
            assert!(close(middle.0, [128, 0, 128]) && close(middle.1, [0, 128, 128]));
            assert!(ended && close(end.0, [0, 0, 255]) && close(end.1, [0, 0, 255]));
        }
    }

    /// `cargo test -- --ignored`
    #[test]
    #[ignore = "draws on the screen"]
    fn the_desktop_can_be_pictured() {
        unsafe {
            let desktop = FindWindowW(w!("Progman"), PCWSTR::null()).unwrap();
            let mut fade = Fade {
                hwnd: create_window(AREA).unwrap(),
                pictures: Vec::new(),
                area: AREA,
                start: Instant::now(),
            };
            assert!(fade.add_picture(desktop));
            let _ = SetLayeredWindowAttributes(fade.hwnd, COLORREF(0), 255, LWA_ALPHA);
            let _ = SetWindowPos(fade.hwnd, HWND_TOPMOST, AREA.left, AREA.top, 400, 300, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            settle();
            let seen: Vec<_> = (0..8).map(|i| pixel(320 + i * 45, 320 + i * 30)).collect();
            println!("desktop {seen:?}");
            assert!(seen.iter().any(|&c| !close(c, [0, 0, 0])), "all black");
        }
    }
}
