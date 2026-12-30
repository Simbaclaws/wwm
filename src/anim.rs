use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, RECT, WPARAM},
    Graphics::Dwm::{
        DwmFlush, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
    },
    UI::WindowsAndMessaging::{GetWindowRect, IsWindow, PostMessageW, WM_USER},
};

use crate::fade::Fade;
use crate::win32::{is_parked, Win32Controller};

/// Posted to the main window when it is time to draw the next step of an animation
pub const WM_ANIM_FRAME: u32 = WM_USER + 30;

const ANIM_DURATION: Duration = Duration::from_millis(180);
/// A program can still resize itself just after a move, for example on a monitor with another
/// scale. So the result is checked once more, this long after the animation.
const SETTLE_DELAY: Duration = Duration::from_millis(120);

struct ActiveTween {
    start_rect: RECT,
    target_rect: RECT,
    start_time: Instant,
    /// Where the window was when it was last asked to move
    asked_at: Option<RECT>,
    arrived: bool,
}

pub struct HyprAnimator {
    tweens: HashMap<isize, ActiveTween>,
    fades: Vec<Fade>,
    fullscreen: Vec<HWND>,
    clock: FrameClock,
    pub active_border_color: COLORREF,
    pub inactive_border_color: COLORREF,
}

impl HyprAnimator {
    pub fn new(main_hwnd: HWND) -> Self {
        Self {
            tweens: HashMap::new(),
            fades: Vec::new(),
            fullscreen: Vec::new(),
            clock: FrameClock::start(main_hwnd),
            // Hyprland-inspired cyan/blue active border (#42A5F5 in BGR) & muted slate inactive
            active_border_color: COLORREF(0x00F5A542),
            inactive_border_color: COLORREF(0x00382E2C),
        }
    }

    /// Applies Windows 11 native DWM rounded corners + active/inactive border glow
    pub fn style_window_border(&self, hwnd: HWND, focused: bool) {
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return;
            }
            let fullscreen = self.fullscreen.contains(&hwnd);
            let corner_pref = if fullscreen { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner_pref as *const _ as *const _,
                std::mem::size_of_val(&corner_pref) as u32,
            );

            let color = if fullscreen {
                COLORREF(DWMWA_COLOR_NONE)
            } else if focused {
                self.active_border_color
            } else {
                self.inactive_border_color
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &color as *const _ as *const _,
                std::mem::size_of::<COLORREF>() as u32,
            );
        }
    }

    /// Remembers which windows cover a whole monitor; they get no border or round corners
    pub fn set_fullscreen(&mut self, windows: Vec<HWND>, win32: &Win32Controller) {
        for &hwnd in self.fullscreen.iter().filter(|h| !windows.contains(h)) {
            win32.set_fullscreen(hwnd, false);
        }
        for &hwnd in windows.iter().filter(|h| !self.fullscreen.contains(h)) {
            win32.set_fullscreen(hwnd, true);
        }
        self.fullscreen = windows;
    }

    /// Explorer forgets it when it restarts
    pub fn repeat_fullscreen(&self, win32: &Win32Controller) {
        for &hwnd in &self.fullscreen {
            win32.set_fullscreen(hwnd, true);
        }
    }

    /// Call this just before switching the windows in `area` to another workspace
    pub fn fade_from_current(&mut self, area: RECT) {
        self.fades.retain(|fade| !fade.covers(area));
        self.fades.extend(Fade::begin(area));
        self.update_clock();
    }

    fn update_clock(&self) {
        self.clock.run(!self.tweens.is_empty() || !self.fades.is_empty());
    }

    /// Stops moving windows, for example because windows are about to be placed directly
    pub fn cancel(&mut self) {
        self.tweens.clear();
        self.update_clock();
    }

    /// Lets the windows glide to these slots. A window without a slot stops moving: it may have
    /// been hidden, and must not be pulled back on screen.
    pub fn animate_layout(&mut self, slots: &[(HWND, RECT)]) {
        let now = Instant::now();
        self.tweens
            .retain(|&key, _| slots.iter().any(|(hwnd, _)| hwnd.0 as isize == key));

        for &(hwnd, target) in slots {
            unsafe {
                if !IsWindow(hwnd).as_bool() {
                    continue;
                }
            }

            let key = hwnd.0 as isize;
            if self.tweens.get(&key).is_some_and(|t| t.target_rect == target) {
                continue; // already on its way there
            }
            // If already mid-tween, start smoothly from its current interpolated rect
            let start_rect = if let Some(existing) = self.tweens.get(&key) {
                sample_tween(existing, now)
            } else {
                let mut r = RECT::default();
                unsafe {
                    if GetWindowRect(hwnd, &mut r).is_err() {
                        r = target;
                    }
                }
                // If window was hidden or minimized, pop from slightly inset center
                if is_parked(&r) || (r.right - r.left) <= 0 || (r.bottom - r.top) <= 0 {
                    let inset_x = (target.right - target.left) / 12;
                    let inset_y = (target.bottom - target.top) / 12;
                    RECT {
                        left: target.left + inset_x,
                        top: target.top + inset_y,
                        right: target.right - inset_x,
                        bottom: target.bottom - inset_y,
                    }
                } else {
                    r
                }
            };

            self.tweens.insert(
                key,
                ActiveTween {
                    start_rect,
                    target_rect: target,
                    start_time: now,
                    asked_at: None,
                    arrived: false,
                },
            );
        }
        self.update_clock();
    }

    /// Advances all active animations by one frame
    pub fn tick(&mut self, win32: &Win32Controller) {
        let now = Instant::now();
        let mut frame: Vec<(HWND, RECT)> = Vec::with_capacity(self.tweens.len());

        self.tweens.retain(|&key, tween| {
            let hwnd = HWND(key as *mut _);
            let mut current = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut current) }.is_err() {
                return false; // the window is gone
            }

            let elapsed = now.saturating_duration_since(tween.start_time);
            if elapsed >= ANIM_DURATION + SETTLE_DELAY {
                if !win32.is_at(hwnd, tween.target_rect) {
                    frame.push((hwnd, tween.target_rect));
                }
                return false;
            }
            if elapsed >= ANIM_DURATION {
                if !tween.arrived {
                    tween.arrived = true;
                    frame.push((hwnd, tween.target_rect));
                }
            } else if tween.asked_at != Some(current) {
                // a slow program that has not handled the previous step yet skips this one;
                // otherwise the steps pile up and it keeps moving long after the others
                tween.asked_at = Some(current);
                frame.push((hwnd, sample_tween(tween, now)));
            }
            true
        });

        win32.apply_layout(&frame);
        self.fades.retain(Fade::tick);
        self.update_clock();
    }
}

/// Hyprland-style cubic ease-out curve: f(t) = 1 - (1 - t)^3
fn sample_tween(tween: &ActiveTween, now: Instant) -> RECT {
    let elapsed = now.saturating_duration_since(tween.start_time);
    let t = (elapsed.as_secs_f32() / ANIM_DURATION.as_secs_f32()).clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - t).powi(3);

    let lerp = |a: i32, b: i32| -> i32 { a + ((b - a) as f32 * ease).round() as i32 };

    RECT {
        left: lerp(tween.start_rect.left, tween.target_rect.left),
        top: lerp(tween.start_rect.top, tween.target_rect.top),
        right: lerp(tween.start_rect.right, tween.target_rect.right),
        bottom: lerp(tween.start_rect.bottom, tween.target_rect.bottom),
    }
}

/// True while a WM_ANIM_FRAME is waiting, so that frames never queue up
static FRAME_PENDING: AtomicBool = AtomicBool::new(false);

pub fn frame_received() {
    FRAME_PENDING.store(false, Ordering::Release);
}

/// Asks for a frame each time Windows refreshes the screen. A normal timer only manages about 60
/// uneven steps per second.
struct FrameClock {
    running: Arc<(Mutex<bool>, Condvar)>,
}

impl FrameClock {
    fn start(main_hwnd: HWND) -> Self {
        let running = Arc::new((Mutex::new(false), Condvar::new()));
        let shared = running.clone();
        let target = main_hwnd.0 as isize;
        thread::spawn(move || loop {
            {
                let Ok(guard) = shared.0.lock() else { return };
                let Ok(_running) = shared.1.wait_while(guard, |running| !*running) else {
                    return;
                };
            }
            let before = Instant::now();
            let flushed = unsafe { DwmFlush() };
            if flushed.is_err() || before.elapsed() < Duration::from_millis(1) {
                thread::sleep(Duration::from_millis(8)); // for example while the screen is off
            }
            if !FRAME_PENDING.swap(true, Ordering::AcqRel) {
                let hwnd = HWND(target as *mut _);
                if unsafe { PostMessageW(hwnd, WM_ANIM_FRAME, WPARAM(0), LPARAM(0)) }.is_err() {
                    frame_received();
                }
            }
        });
        Self { running }
    }

    fn run(&self, on: bool) {
        if let Ok(mut running) = self.running.0.lock() {
            *running = on;
            self.running.1.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, PeekMessageW, MSG, PM_REMOVE,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };

    /// A window that needs `slowness` for every message it handles
    fn with_window(slowness: Duration, act: impl FnOnce(HWND)) {
        let (send, hwnd) = mpsc::channel();
        let (stop, stopped) = mpsc::channel::<()>();
        let owner = thread::spawn(move || unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("Static"), w!("wwm test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE, 900, 100, 400, 300, None, None, None, None,
            )
            .unwrap();
            send.send(hwnd.0 as isize).unwrap();
            let mut msg = MSG::default();
            while stopped.try_recv() == Err(mpsc::TryRecvError::Empty) {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                thread::sleep(slowness);
            }
            let _ = DestroyWindow(hwnd);
        });
        act(HWND(hwnd.recv().unwrap() as *mut _));
        drop(stop);
        owner.join().unwrap();
    }

    /// Plays the whole animation; returns the left edge after every frame
    fn play(anim: &mut HyprAnimator, win32: &Win32Controller, hwnd: HWND) -> Vec<i32> {
        let mut seen = Vec::new();
        let start = Instant::now();
        while !anim.tweens.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(2), "never finished");
            anim.tick(win32);
            unsafe {
                let _ = DwmFlush();
                let mut r = RECT::default();
                GetWindowRect(hwnd, &mut r).unwrap();
                seen.push(r.left);
            }
        }
        seen.dedup();
        seen
    }

    const TARGET: RECT = RECT { left: 100, top: 120, right: 700, bottom: 520 };

    #[test]
    fn a_window_glides_to_its_slot() {
        with_window(Duration::from_millis(1), |hwnd| {
            let win32 = Win32Controller::without_taskbar();
            let mut anim = HyprAnimator::new(HWND::default());
            anim.animate_layout(&[(hwnd, TARGET)]);
            let seen = play(&mut anim, &win32, hwnd);
            assert!(seen.len() >= 5, "only {} steps: {seen:?}", seen.len());
            assert!(seen.windows(2).all(|p| p[1] <= p[0]), "went back and forth: {seen:?}");
            assert!(win32.is_at(hwnd, TARGET));
        });
    }

    #[test]
    fn a_slow_program_still_arrives_in_time() {
        with_window(Duration::from_millis(40), |hwnd| {
            let win32 = Win32Controller::without_taskbar();
            let mut anim = HyprAnimator::new(HWND::default());
            anim.animate_layout(&[(hwnd, TARGET)]);
            play(&mut anim, &win32, hwnd);
            assert!(win32.is_at(hwnd, TARGET));
        });
    }

    #[test]
    fn a_window_that_lost_its_slot_stops_moving() {
        with_window(Duration::from_millis(1), |hwnd| {
            let mut anim = HyprAnimator::new(HWND::default());
            anim.animate_layout(&[(hwnd, TARGET)]);
            anim.animate_layout(&[]);
            assert!(anim.tweens.is_empty());
        });
    }
}
