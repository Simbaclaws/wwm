use std::collections::{HashMap, HashSet};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::HMONITOR,
};

pub const MAX_WORKSPACES: usize = 9;
pub const MAX_SLOTS_PER_WS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Down,
    Up,
    Right,
}

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub index: usize,
    pub hmonitor: HMONITOR,
    pub work_area: RECT,
    pub active_ws: usize, // 1-based workspace ID (1..=9)
}

#[derive(Debug, Clone)]
pub struct Workspace {
    pub id: usize, // 1..=9
    pub monitor_index: usize,
    pub windows: Vec<HWND>,
    pub monocle: bool,
    pub last_focused: Option<HWND>,
}

impl Workspace {
    pub fn new(id: usize, monitor_index: usize) -> Self {
        Self {
            id,
            monitor_index,
            windows: Vec::with_capacity(MAX_SLOTS_PER_WS),
            monocle: false,
            last_focused: None,
        }
    }

    pub fn is_full(&self) -> bool {
        self.windows.len() >= MAX_SLOTS_PER_WS
    }

    /// Calculates exact pixel RECTs for 1..=4 windows (or single monocle window)
    pub fn calculate_layout(&self, work_area: RECT, gap: i32) -> Vec<(HWND, RECT)> {
        let mut out = Vec::with_capacity(self.windows.len());
        if self.windows.is_empty() {
            return out;
        }

        let pad = |l: i32, t: i32, r: i32, b: i32| RECT {
            left: work_area.left + l + gap,
            top: work_area.top + t + gap,
            right: work_area.left + r - gap,
            bottom: work_area.top + b - gap,
        };

        let w = work_area.right - work_area.left;
        let h = work_area.bottom - work_area.top;

        if self.monocle {
            let target = self
                .last_focused
                .filter(|h| self.windows.contains(h))
                .unwrap_or(self.windows[0]);
            out.push((target, pad(0, 0, w, h)));
            return out;
        }

        let half_w = w / 2;
        let half_h = h / 2;

        match self.windows.len() {
            1 => {
                out.push((self.windows[0], pad(0, 0, w, h)));
            }
            2 => {
                out.push((self.windows[0], pad(0, 0, half_w, h)));
                out.push((self.windows[1], pad(half_w, 0, w, h)));
            }
            3 => {
                out.push((self.windows[0], pad(0, 0, half_w, h)));
                out.push((self.windows[1], pad(half_w, 0, w, half_h)));
                out.push((self.windows[2], pad(half_w, half_h, w, h)));
            }
            _ => {
                out.push((self.windows[0], pad(0, 0, half_w, half_h)));
                out.push((self.windows[1], pad(0, half_h, half_w, h)));
                out.push((self.windows[2], pad(half_w, 0, w, half_h)));
                out.push((self.windows[3], pad(half_w, half_h, w, h)));
            }
        }

        out
    }
}

pub struct WmState {
    pub monitors: Vec<MonitorInfo>,
    pub workspaces: Vec<Workspace>, // Index 0 = WS 1, Index 8 = WS 9
    pub window_to_ws: HashMap<isize, usize>, // HWND.0 -> 1-based WS ID
    pub focused_window: Option<HWND>,
    pub gap: i32,
    pub game_workspace: usize,
    pub game_active: bool,
    pub ignored_exes: HashSet<String>,
    pub game_exes: HashSet<String>,
    pub app_rules: HashMap<String, usize>, // exe_name (lowercase) -> target WS (1..=9)
}

impl WmState {
    pub fn new() -> Self {
        let mut workspaces = Vec::with_capacity(MAX_WORKSPACES);
        for id in 1..=MAX_WORKSPACES {
            let mon_idx = (id - 1) / 3;
            workspaces.push(Workspace::new(id, mon_idx));
        }

        Self {
            monitors: Vec::new(),
            workspaces,
            window_to_ws: HashMap::new(),
            focused_window: None,
            gap: 6,
            game_workspace: 5,
            game_active: false,
            ignored_exes: HashSet::new(),
            game_exes: HashSet::new(),
            app_rules: HashMap::new(),
        }
    }

    /// Dynamically partitions workspaces 1..=9 across `N` connected monitors (left-to-right)
    pub fn update_monitors(&mut self, mut detected: Vec<(HMONITOR, RECT)>) {
        detected.sort_by_key(|(_, rect)| rect.left);

        let old_active: HashMap<usize, usize> = self
            .monitors
            .iter()
            .map(|m| (m.index, m.active_ws))
            .collect();

        self.monitors.clear();
        let count = detected.len().max(1);

        // - 1 monitor:   Mon 0 gets 1..=9
        // - 2 monitors:  Mon 0 gets 1..=5, Mon 1 gets 6..=9
        // - 3+ monitors: Mon 0 gets 1..=3, Mon 1 gets 4..=6, Mon 2 gets 7..=9
        for ws in &mut self.workspaces {
            ws.monitor_index = if count >= 3 {
                ((ws.id - 1) / 3).min(count - 1)
            } else if count == 2 {
                if ws.id <= 5 { 0 } else { 1 }
            } else {
                0
            };
        }

        for (idx, (hmon, rect)) in detected.into_iter().enumerate() {
            let default_ws = self
                .workspaces
                .iter()
                .find(|w| w.monitor_index == idx)
                .map(|w| w.id)
                .unwrap_or(1);

            let active_ws = old_active
                .get(&idx)
                .copied()
                .filter(|&ws_id| self.ws(ws_id).monitor_index == idx)
                .unwrap_or(default_ws);

            self.monitors.push(MonitorInfo {
                index: idx,
                hmonitor: hmon,
                work_area: rect,
                active_ws,
            });
        }
    }

    /// Returns the exact list of workspace IDs assigned to `mon_idx`
    pub fn workspaces_for_monitor(&self, mon_idx: usize) -> Vec<usize> {
        self.workspaces
            .iter()
            .filter(|w| w.monitor_index == mon_idx)
            .map(|w| w.id)
            .collect()
    }

    pub fn ws(&self, id: usize) -> &Workspace {
        &self.workspaces[(id - 1).min(MAX_WORKSPACES - 1)]
    }

    pub fn ws_mut(&mut self, id: usize) -> &mut Workspace {
        &mut self.workspaces[(id - 1).min(MAX_WORKSPACES - 1)]
    }

    pub fn is_workspace_visible(&self, ws_id: usize) -> bool {
        let mon_idx = self.ws(ws_id).monitor_index;
        self.monitors
            .get(mon_idx)
            .map(|m| m.active_ws == ws_id)
            .unwrap_or(false)
    }

    /// Returns all HWNDs that are currently supposed to be HIDDEN
    pub fn all_hidden_windows(&self) -> Vec<HWND> {
        let mut hidden = Vec::new();
        for ws in &self.workspaces {
            if !self.is_workspace_visible(ws.id) {
                hidden.extend(ws.windows.iter().copied());
            } else if ws.monocle && ws.windows.len() > 1 {
                let active = ws
                    .last_focused
                    .filter(|h| ws.windows.contains(h))
                    .unwrap_or(ws.windows[0]);
                for &w in &ws.windows {
                    if w != active {
                        hidden.push(w);
                    }
                }
            }
        }
        hidden
    }

    /// Finds the best workspace on a monitor (handles 4-window auto-overflow)
    pub fn resolve_target_workspace(&self, preferred_ws: usize) -> usize {
        let preferred = preferred_ws.clamp(1, MAX_WORKSPACES);
        if !self.ws(preferred).is_full() {
            return preferred;
        }

        let mon_idx = self.ws(preferred).monitor_index;
        for ws in &self.workspaces {
            if ws.monitor_index == mon_idx && !ws.is_full() {
                return ws.id;
            }
        }

        for ws in &self.workspaces {
            if !ws.is_full() {
                return ws.id;
            }
        }

        preferred
    }

    /// Adds a window to a workspace (with auto-overflow) and returns its assigned workspace ID
    pub fn add_window(&mut self, hwnd: HWND, preferred_ws: usize) -> Option<usize> {
        if let Some(&existing) = self.window_to_ws.get(&(hwnd.0 as isize)) {
            return Some(existing);
        }

        let target_ws = self.resolve_target_workspace(preferred_ws);
        if self.ws(target_ws).is_full() {
            return None;
        }

        let ws = self.ws_mut(target_ws);
        ws.windows.push(hwnd);
        ws.last_focused = Some(hwnd);
        let mon_idx = ws.monitor_index;
        self.window_to_ws.insert(hwnd.0 as isize, target_ws);

        if let Some(mon) = self.monitors.get_mut(mon_idx) {
            mon.active_ws = target_ws;
        }

        Some(target_ws)
    }

    /// Removes a window cleanly from whichever workspace owns it
    pub fn remove_window(&mut self, hwnd: HWND) -> Option<usize> {
        let ws_id = self.window_to_ws.remove(&(hwnd.0 as isize))?;
        let ws = self.ws_mut(ws_id);
        ws.windows.retain(|&w| w != hwnd);
        if ws.last_focused == Some(hwnd) {
            ws.last_focused = ws.windows.last().copied();
        }
        if ws.windows.len() <= 1 {
            ws.monocle = false;
        }
        let new_last_focused = ws.last_focused;
        if self.focused_window == Some(hwnd) {
            self.focused_window = new_last_focused;
        }
        Some(ws_id)
    }

    /// Switches to workspace `target_ws` on its assigned monitor.
    /// Returns `(windows_to_hide, windows_to_show, focus_target)`
    pub fn switch_workspace(
        &mut self,
        target_ws: usize,
    ) -> (Vec<HWND>, Vec<HWND>, Option<HWND>) {
        let target_ws = target_ws.clamp(1, MAX_WORKSPACES);
        let mon_idx = self.ws(target_ws).monitor_index;

        let prev_ws = match self.monitors.get(mon_idx) {
            Some(m) if m.active_ws != target_ws => m.active_ws,
            _ => {
                let focus = self
                    .ws(target_ws)
                    .last_focused
                    .or_else(|| self.ws(target_ws).windows.first().copied());
                return (Vec::new(), Vec::new(), focus);
            }
        };

        let to_hide = self.ws(prev_ws).windows.clone();

        if let Some(mon) = self.monitors.get_mut(mon_idx) {
            mon.active_ws = target_ws;
        }

        let target = self.ws(target_ws);
        let to_show = if target.monocle && !target.windows.is_empty() {
            let active = target
                .last_focused
                .filter(|h| target.windows.contains(h))
                .unwrap_or(target.windows[0]);
            vec![active]
        } else {
            target.windows.clone()
        };

        let focus = target
            .last_focused
            .filter(|h| to_show.contains(h))
            .or_else(|| to_show.first().copied());

        (to_hide, to_show, focus)
    }

    /// Moves a window from its current workspace to `target_ws`
    pub fn move_window_to_workspace(&mut self, hwnd: HWND, target_ws: usize) -> Option<(usize, usize)> {
        let target_ws = target_ws.clamp(1, MAX_WORKSPACES);
        let src_ws = *self.window_to_ws.get(&(hwnd.0 as isize))?;
        if src_ws == target_ws || self.ws(target_ws).is_full() {
            return None;
        }

        self.remove_window(hwnd);
        let ws = self.ws_mut(target_ws);
        ws.windows.push(hwnd);
        ws.last_focused = Some(hwnd);
        self.window_to_ws.insert(hwnd.0 as isize, target_ws);

        Some((src_ws, target_ws))
    }

    /// 2D spatial neighbor search across all visible workspaces on all monitors (for Win + HJKL)
    pub fn find_spatial_neighbor(&self, current: HWND, dir: Direction) -> Option<HWND> {
        let mut rects: Vec<(HWND, RECT)> = Vec::new();
        for mon in &self.monitors {
            let ws = self.ws(mon.active_ws);
            rects.extend(ws.calculate_layout(mon.work_area, self.gap));
        }

        let (_, cur_rect) = rects.iter().find(|(h, _)| *h == current)?;
        let cur_cx = (cur_rect.left + cur_rect.right) / 2;
        let cur_cy = (cur_rect.top + cur_rect.bottom) / 2;

        let mut best: Option<(HWND, i64)> = None;

        for &(cand_hwnd, cand_rect) in &rects {
            if cand_hwnd == current {
                continue;
            }
            let cx = (cand_rect.left + cand_rect.right) / 2;
            let cy = (cand_rect.top + cand_rect.bottom) / 2;

            let dx = cx - cur_cx;
            let dy = cy - cur_cy;

            let valid = match dir {
                Direction::Left => dx < -10,
                Direction::Right => dx > 10,
                Direction::Up => dy < -10,
                Direction::Down => dy > 10,
            };

            if !valid {
                continue;
            }

            let dist_sq = match dir {
                Direction::Left | Direction::Right => (dx as i64).pow(2) + (dy as i64 * 3).pow(2),
                Direction::Up | Direction::Down => (dy as i64).pow(2) + (dx as i64 * 3).pow(2),
            };

            if best.map_or(true, |(_, best_d)| dist_sq < best_d) {
                best = Some((cand_hwnd, dist_sq));
            }
        }

        best.map(|(h, _)| h)
    }

    /// Returns the index of the adjacent monitor (sorted left-to-right) in `dir`
    pub fn adjacent_monitor(&self, mon_idx: usize, dir: Direction) -> Option<usize> {
        match dir {
            Direction::Left => mon_idx.checked_sub(1),
            Direction::Right => {
                let next = mon_idx + 1;
                if next < self.monitors.len() {
                    Some(next)
                } else {
                    None
                }
            }
            Direction::Up | Direction::Down => None,
        }
    }

    /// Moves `hwnd` to `dst_mon_idx`'s active workspace (with auto-overflow) and updates focus
    pub fn move_window_to_monitor(
        &mut self,
        hwnd: HWND,
        dst_mon_idx: usize,
    ) -> Option<(usize, usize)> {
        let src_ws = *self.window_to_ws.get(&(hwnd.0 as isize))?;
        let dst_active_ws = self.monitors.get(dst_mon_idx)?.active_ws;
        let target_ws = self.resolve_target_workspace(dst_active_ws);
        if target_ws == src_ws || self.ws(target_ws).is_full() {
            return None;
        }

        let (src, landed_ws) = self.move_window_to_workspace(hwnd, target_ws)?;
        let landed_mon_idx = self.ws(landed_ws).monitor_index;
        if let Some(mon) = self.monitors.get_mut(landed_mon_idx) {
            mon.active_ws = landed_ws;
        }
        self.focused_window = Some(hwnd);
        Some((src, landed_ws))
    }

    /// Handles a window dropped after mouse drag (`EVENT_SYSTEM_MOVESIZEEND`).
    /// Transfers across monitors or swaps slots when dropped onto a sibling on the same monitor.
    pub fn handle_window_dropped(
        &mut self,
        hwnd: HWND,
        dropped_monitor: HMONITOR,
        drop_center: (i32, i32),
    ) -> bool {
        let src_ws = match self.window_to_ws.get(&(hwnd.0 as isize)).copied() {
            Some(id) => id,
            None => return false,
        };
        let src_mon_idx = self.ws(src_ws).monitor_index;

        let (dst_mon_idx, dst_active_ws, dst_work_area) = match self
            .monitors
            .iter()
            .find(|m| m.hmonitor == dropped_monitor)
        {
            Some(m) => (m.index, m.active_ws, m.work_area),
            None => return false,
        };

        if dst_mon_idx != src_mon_idx {
            return self.move_window_to_monitor(hwnd, dst_mon_idx).is_some();
        }

        if src_ws != dst_active_ws {
            return false;
        }

        let (cx, cy) = drop_center;
        let slots = self.ws(src_ws).calculate_layout(dst_work_area, self.gap);
        if let Some((slot_hwnd, _)) = slots.into_iter().find(|&(slot_h, r)| {
            slot_h != hwnd && cx >= r.left && cx <= r.right && cy >= r.top && cy <= r.bottom
        }) {
            return self.swap_windows(hwnd, slot_hwnd);
        }

        false
    }

    /// Swaps two windows in their slots (even across monitors) for Win + Shift + HJKL
    pub fn swap_windows(&mut self, a: HWND, b: HWND) -> bool {
        if a == b {
            return false;
        }
        let ws_a = match self.window_to_ws.get(&(a.0 as isize)).copied() {
            Some(id) => id,
            None => return false,
        };
        let ws_b = match self.window_to_ws.get(&(b.0 as isize)).copied() {
            Some(id) => id,
            None => return false,
        };

        let pos_a = self.ws(ws_a).windows.iter().position(|&w| w == a);
        let pos_b = self.ws(ws_b).windows.iter().position(|&w| w == b);

        if let (Some(ia), Some(ib)) = (pos_a, pos_b) {
            if ws_a == ws_b {
                self.ws_mut(ws_a).windows.swap(ia, ib);
            } else {
                self.ws_mut(ws_a).windows[ia] = b;
                self.ws_mut(ws_b).windows[ib] = a;
                self.window_to_ws.insert(a.0 as isize, ws_b);
                self.window_to_ws.insert(b.0 as isize, ws_a);
            }
            true
        } else {
            false
        }
    }
}
