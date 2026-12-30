use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{BOOL, COLORREF, HWND, RECT},
    Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAK,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    },
    UI::WindowsAndMessaging::{GetWindowRect, IsWindow},
};

use crate::win32::{is_parked, Win32Controller};

const ANIM_DURATION_MS: u64 = 140; // Crisp Hyprland-style 140ms ease-out glide

#[derive(Clone, Copy)]
struct ActiveTween {
    start_rect: RECT,
    target_rect: RECT,
    start_time: Instant,
    duration: Duration,
    cloak_on_finish: bool,
}

pub struct HyprAnimator {
    tweens: HashMap<isize, ActiveTween>,
    pub active_border_color: COLORREF,
    pub inactive_border_color: COLORREF,
}

impl HyprAnimator {
    pub fn new() -> Self {
        Self {
            tweens: HashMap::new(),
            // Hyprland-inspired cyan/blue active border (#42A5F5 in BGR) & muted slate inactive
            active_border_color: COLORREF(0x00F5A542),
            inactive_border_color: COLORREF(0x00382E2C),
        }
    }

    pub fn is_animating(&self) -> bool {
        !self.tweens.is_empty()
    }

    /// Applies Windows 11 native DWM rounded corners + active/inactive border glow
    pub fn style_window_border(&self, hwnd: HWND, focused: bool) {
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return;
            }
            let corner_pref = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner_pref as *const _ as *const _,
                std::mem::size_of_val(&corner_pref) as u32,
            );

            let color = if focused {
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

    /// Queues smooth cubic-bezier transitions for a set of `(HWND, target_RECT)` slots
    pub fn animate_layout(&mut self, slots: &[(HWND, RECT)]) {
        let now = Instant::now();
        let dur = Duration::from_millis(ANIM_DURATION_MS);

        for &(hwnd, target) in slots {
            unsafe {
                if !IsWindow(hwnd).as_bool() {
                    continue;
                }
            }

            let key = hwnd.0 as isize;
            // If already mid-tween, start smoothly from its current interpolated rect
            let current_rect = if let Some(existing) = self.tweens.get(&key) {
                sample_tween(existing, now)
            } else {
                let mut r = RECT::default();
                unsafe {
                    if GetWindowRect(hwnd, &mut r).is_err() {
                        r = target;
                    }
                }
                // If window just spawned far away or minimized, pop from slightly inset center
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

            // Skip animation if already within 2px of target
            if (current_rect.left - target.left).abs() <= 2
                && (current_rect.top - target.top).abs() <= 2
                && (current_rect.right - target.right).abs() <= 2
                && (current_rect.bottom - target.bottom).abs() <= 2
            {
                self.tweens.remove(&key);
                continue;
            }

            self.tweens.insert(
                key,
                ActiveTween {
                    start_rect: current_rect,
                    target_rect: target,
                    start_time: now,
                    duration: dur,
                    cloak_on_finish: false,
                },
            );
        }
    }

    /// Queues a smooth horizontal workspace slide-in animation when switching workspaces
    pub fn animate_workspace_slide(&mut self, slots: &[(HWND, RECT)], from_right: bool) {
        let now = Instant::now();
        let dur = Duration::from_millis(ANIM_DURATION_MS);

        for &(hwnd, target) in slots {
            let w = target.right - target.left;
            let offset = if from_right { w / 4 } else { -w / 4 };
            let start = RECT {
                left: target.left + offset,
                top: target.top,
                right: target.right + offset,
                bottom: target.bottom,
            };

            self.tweens.insert(
                hwnd.0 as isize,
                ActiveTween {
                    start_rect: start,
                    target_rect: target,
                    start_time: now,
                    duration: dur,
                    cloak_on_finish: false,
                },
            );
        }
    }

    /// Advances all active animations by one frame (~120Hz) and applies batched positions
    pub fn tick(&mut self, win32: &Win32Controller) -> bool {
        if self.tweens.is_empty() {
            return false;
        }

        let now = Instant::now();
        let mut frame_batch: Vec<(HWND, RECT)> = Vec::with_capacity(self.tweens.len());
        let mut finished: Vec<(isize, bool)> = Vec::new();

        for (&key, tween) in &self.tweens {
            let hwnd = HWND(key as *mut _);
            unsafe {
                if !IsWindow(hwnd).as_bool() {
                    finished.push((key, false));
                    continue;
                }
            }

            let elapsed = now.saturating_duration_since(tween.start_time);
            if elapsed >= tween.duration {
                frame_batch.push((hwnd, tween.target_rect));
                finished.push((key, tween.cloak_on_finish));
            } else {
                frame_batch.push((hwnd, sample_tween(tween, now)));
            }
        }

        win32.apply_layout(&frame_batch);

        for (key, should_cloak) in finished {
            self.tweens.remove(&key);
            if should_cloak {
                let hwnd = HWND(key as *mut _);
                unsafe {
                    let cloak = BOOL::from(true);
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAK,
                        &cloak as *const _ as *const _,
                        std::mem::size_of::<BOOL>() as u32,
                    );
                }
            }
        }

        !self.tweens.is_empty()
    }
}

/// Hyprland-style cubic ease-out curve: f(t) = 1 - (1 - t)^3
fn sample_tween(tween: &ActiveTween, now: Instant) -> RECT {
    let raw_t = now
        .saturating_duration_since(tween.start_time)
        .as_secs_f32()
        / tween.duration.as_secs_f32().max(0.001);
    let t = raw_t.clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - t).powi(3);

    let lerp = |a: i32, b: i32| -> i32 { a + ((b - a) as f32 * ease).round() as i32 };

    RECT {
        left: lerp(tween.start_rect.left, tween.target_rect.left),
        top: lerp(tween.start_rect.top, tween.target_rect.top),
        right: lerp(tween.start_rect.right, tween.target_rect.right),
        bottom: lerp(tween.start_rect.bottom, tween.target_rect.bottom),
    }
}
