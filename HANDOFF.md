# Project Handoff: Lightweight Native Windows 11 Tiling & Per-Monitor Workspace Manager (C++)

## 1. Project Goal & Philosophy

Build an ultra-low-latency, zero-dependency C++20 Win32 daemon (`wm.exe`) that replicates an Omarchy / Hyprland-style tiling and workspace workflow on Windows 11 **without** using Windows' slow global Virtual Desktops or heavy third-party window managers.

- **Core Architecture:** Maintain 9 in-memory lists of `HWND`s (`g_workspaces[0..8]`) mapped statically across 3 monitors sorted left-to-right:
  - **Monitor 1 (Left):** Workspaces `1, 2, 3` (indices `0..2`)
  - **Monitor 2 (Center / Main):** Workspaces `4, 5, 6` (indices `3..5`)
  - **Monitor 3 (Right):** Workspaces `7, 8, 9` (indices `6..8`)
- **Zero-Lag Workspace Switching:** Show/hide windows per monitor using native `ShowWindow(hwnd, SW_SHOW / SW_HIDE)` instead of Windows Virtual Desktops, so switching a workspace on one monitor never touches or redraws the other two monitors.

---

## 2. What Is Already Built (`main.cpp`)

The current `main.cpp` prototype implements:

1. **Monitor Detection:** Enumerates monitors via `EnumDisplayMonitors`, sorts them left-to-right by `rcWork.left`, and sets DPI awareness (`DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`).
2. **1 -> 2 -> 3 -> 4 Auto-Tiling Progression (`TileWorkspace`):**
   - **1 window:** Fullscreen (`SW_MAXIMIZE`).
   - **2 windows:** 50% Left / 50% Right split.
   - **3 windows:** 50% Left master, 25% Top-Right, 25% Bottom-Right.
   - **4+ windows:** 4 quadrants (Top-Left, Bottom-Left, Top-Right, Bottom-Right).
   - Compensates for Windows 11 invisible drop-shadow borders using `DwmGetWindowAttribute(..., DWMWA_EXTENDED_FRAME_BOUNDS, ...)`.
3. **Hooks & Keybindings:**
   - `WH_KEYBOARD_LL` hook: `Win + 1..9` (switch workspace), `Win + Shift + 1..9` (move window to workspace/monitor), `Win + H/L` & `Win + Left/Right` (1D focus cycling), `Win + Shift + Left/Right` (swap window slot or jump to adjacent monitor).
   - `SetWinEventHook` (`EVENT_OBJECT_SHOW` & `EVENT_OBJECT_DESTROY`): Automatically captures newly spawned windows into the active workspace on their monitor and re-tiles on open/close.
4. **Crash/Exit Safety:** `SetConsoleCtrlHandler` and `atexit` restore all `SW_HIDE` windows so no windows are stranded invisibly on exit.

---

## 3. Remaining Features to Implement (Agent Tasks)

### Task 1: True 2D Spatial Focus & Movement (`Win + H/J/K/L` & `Win + Shift + H/J/K/L`)

- **Current limitation:** `FocusWindowDirection` only cycles 1D (`index ± 1`), and `J`/`K` (Up/Down) are not bound yet.
- **Requirement:**
  - Implement true 2D directional focus for `Win + H` (Left), `Win + J` (Down), `Win + K` (Up), `Win + L` (Right) and `Win + Arrow` keys using `GetWindowRect` center-point comparison across all **currently visible** windows across **all monitors** (so pressing `Win + L` on the right edge of Monitor 1 moves focus seamlessly onto Monitor 2).
  - Bind `Win + Shift + H/J/K/L` and `Win + Shift + Up/Down/Left/Right` to swap window positions spatially within the current workspace (e.g., swapping Top-Right and Bottom-Right in a 3-window layout) or teleport across monitor boundaries when at an edge.

### Task 2: Process Filtering & Muscle-Memory Startup App Rules

- **Current limitation:** `IsManageableWindow` only checks window styles/classes; transient splash screens (e.g., Discord updater, Steam login) can trigger false tiles, and apps always spawn on whichever monitor they open on.
- **Requirement:**
  - Add a helper `GetProcessExeName(HWND hwnd)` using `GetWindowThreadProcessId` + `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `QueryFullProcessImageNameW`.
  - **Ignore List:** Ignore known splash/popup executables or tiny minimum window sizes (e.g., width `< 250px` or height `< 200px`) in `EVENT_OBJECT_SHOW`.
  - **App-to-Workspace Rules:** Add a configurable map (loaded from a simple `config.ini` or `rules.json` next to the `.exe`) that forces specific executables onto specific workspaces upon launch (e.g., `Code.exe -> Workspace 4`, `Discord.exe -> Workspace 7`, `chrome.exe -> Workspace 1`), moving them immediately even if that workspace is currently hidden.

### Task 3: Handle Minimized, Maximized & Fullscreen Edge Cases

- **Current limitation:** Clicking a window's minimize button or fullscreening a video/game (`F11` / borderless fullscreen) can desync `g_workspaces` state.
- **Requirement:**
  - Hook `EVENT_SYSTEM_MINIMIZESTART` / `EVENT_SYSTEM_MINIMIZEEND` so minimized windows are temporarily excluded from `TileWorkspace` (re-tiling remaining windows) and restored back into the layout when unminimized.
  - Detect true fullscreen games/videos (window rect equals `MONITORINFO.rcMonitor`) and avoid forcing `SetWindowPos` over them while active.

### Task 4: Background / Tray Execution & Hotkey Polish

- **Requirement:**
  - Add a build target or flag to run without a visible console window (`WinMain` / `/SUBSYSTEM:WINDOWS`) with a minimal System Tray icon (`Shell_NotifyIconW`) offering two menu items: **Reload Rules** and **Exit (Restore All Windows)**.
  - Add `Win + Shift + Q` to cleanly close the focused window (`PostMessage(hwnd, WM_CLOSE, 0, 0)`).
  - Add `Win + F` to toggle temporary fullscreen/maximize on the active window without losing its workspace slot.
  - Ensure `WH_KEYBOARD_LL` cleanly suppresses Windows Start Menu popups when `Win` combos are intercepted (send dummy `0xFF` key event on key release if a hotkey triggered).

### Task 5: 4-Window Auto-Overflow (Option 2)

- Cap every workspace at `MAX_WINDOWS_PER_WS = 4`.
- When a new window spawns on Monitor `M` (which owns workspaces `M*3`, `M*3 + 1`, `M*3 + 2`) and the active workspace already has 4 windows:
  1. Find the next workspace on that same monitor with `< 4` windows (wrapping within `[M*3 .. M*3 + 2]`).
  2. Assign the new window to that workspace and call `SwitchWorkspace(nextWs)` so the user immediately sees their new app cleanly tiled without crowding.
  3. Only if all 3 workspaces on that monitor already have 4 windows (`12` windows total on one monitor), stack any 13th+ window into the Bottom-Right quadrant of the active workspace.

### Task 6: Automatic System-Wide Game Detection & `F11` Monocle Mode

- **Automatic Game Detection (`IsGameWindow(HWND hwnd)`):**
  - Automatically classify any window as a game without requiring manual per-game entries (keep `:game` in `rules.ini` only as an optional manual override) if ANY of the following are true:
    1. `SHQueryUserNotificationState` returns `QUNS_RUNNING_D3D_FULL_SCREEN` while `hwnd` is the foreground window.
    2. The window is borderless (`!(style & WS_CAPTION)`) AND its `GetWindowRect` covers the full monitor (`EqualRect(&winRect, &monitorInfo.rcMonitor)`), excluding shell/desktop classes (`Progman`, `WorkerW`, `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`).
    3. The executable's full path (`QueryFullProcessImageNameW`) contains common game library paths (`\steamapps\common\`, `\Epic Games\`, `\XboxGames\`, `\Riot Games\`, `\GOG Galaxy\`) AND the window dimensions are `>= 800x600`.
- **Main Display & Exclusive Single-Window Game Workspace:**
  - Use `DefaultGameWorkspace = 5` in `rules.ini` (1-indexed, Workspace 5 on the Center/Main display; also allow per-game overrides like `cs2.exe = 6:game` on the main display).
  - When `IsGameWindow(hwnd)` spawns:
    1. **Evict existing apps:** Move all non-game windows currently in that target game workspace (`gameWs`) to the other sibling workspaces on the **same main display** (picking whichever sibling workspace on that monitor has `< 4` windows, e.g., Workspace 4 or Workspace 6) and call `TileWorkspace` on those destination workspaces.
    2. **Assign & Switch:** Place the game `HWND` as the **sole window** in `gameWs` and immediately call `SwitchWorkspace(gameWs)` so the main display switches directly to the game.
    3. **Lock while active:** While a workspace contains an active game window (`HasGameWindow(ws) == true`), treat its capacity as `1/1`. Any newly spawned non-game window on the main display must automatically route to one of the other sibling workspaces on that display instead of sharing the game's workspace.
- **Preserve Windows Fullscreen Optimizations (FSO) & Overlays:**
  - Track games in `g_workspaces` and hide/show them with `ShowWindow(SW_HIDE / SW_SHOW)` on workspace switches, **but NEVER call `SetWindowPos`, `SW_RESTORE`, or `SW_MAXIMIZE` on any `IsGameWindow(hwnd)` window** so Windows 11 FSO, Independent Flip, and Xbox Game Bar / NVIDIA overlays remain completely untouched.
- **`Win + F` Monocle Mode:**
  - Track `bool g_monocle[9]`. Pressing `Win + F` on a managed non-game window toggles monocle mode for that workspace:
    - **When ON:** `ShowWindow(sibling, SW_HIDE)` for all other windows in `activeWs`, and fullscreen the active window (`rcMonitor` borderless).
    - **When OFF:** Restore border/geometry, `ShowWindow(sibling, SW_SHOW)` on all hidden siblings in `activeWs`, and call `TileWorkspace(activeWs)` to snap everything back into place.
  - Automatically exit monocle mode if the user switches workspaces or a new window spawns in that workspace.

### Task 7: Lightweight Workspace Indicator Overlay (Taskbar / Top Bar)

- Do **not** animate `SetWindowPos` on application windows (keep tiling 0ms instant to avoid DWM/Electron lag).
- Create a lightweight, hardware-accelerated or double-buffered GDI+ / Direct2D overlay window (`WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) anchored cleanly on the Windows 11 taskbar (querying `Shell_TrayWnd` rect, positioned to the left of the system tray clock) or configurable as a slim top bar.
- Render workspace pills `[1][2][3]  [4][5][6]  [7][8][9]` showing:
  - Active workspace per monitor (accent color)
  - Occupied inactive workspaces (subtle border/dot)
  - Empty workspaces (muted)
  - Monocle indicator badge when `g_monocle[ws]` is active.
- Support left-clicking any workspace pill to call `SwitchWorkspace(idx)` without stealing window focus (`WS_EX_NOACTIVATE`).

---

## 4. Technical Constraints & Coding Guidelines

- **Language / Toolchain:** C++20, MSVC (`cl /std:c++20 /EHsc /O2`) or MinGW-w64 (`g++ -std=c++20 -O2`). Link only standard Windows libraries (`user32.lib`, `dwmapi.lib`, `gdi32.lib`, `shell32.lib`). No heavy external GUI frameworks.
- **Performance:** Keep the `LowLevelKeyboardProc` callback strictly non-blocking—always `PostMessage` custom `WM_APP + N` events to the main thread message loop rather than calling `SetWindowPos` or `ShowWindow` inside the hook callback (Windows will silently unhook `WH_KEYBOARD_LL` if it takes >200ms).
- **Safety:** Every exit path (tray exit, `WM_QUERYENDSESSION` on shutdown, unhandled exception filter `SetUnhandledExceptionFilter`) **must** call `RestoreAllWindows()`.
  google@hylke.it
