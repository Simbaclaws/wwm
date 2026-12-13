# wwm — Win32 Window Manager

**wwm** is an ultra-lightweight, zero-dependency dynamic tiling and per-monitor workspace manager for Windows 11 written in C++20.
It can be considered a suckless tool and is roughly 2000 lines of code.

Inspired by `dwm` and `Hyprland`, `wwm` brings deterministic tiling, 2D vim-style navigation, and instant per-monitor workspaces to Windows without relying on sluggish Windows Virtual Desktops or heavy third-party compositors.

## Philosophy & Architecture

- **Zero Dependencies:** Compiles to a single standalone executable (`wwm.exe`) linking only native Win32 libraries (`user32`, `dwmapi`, `gdiplus`, `shell32`).
- **Sub-Millisecond Workspace Switching:** Instead of fighting Windows' slow global Virtual Desktops, `wwm` manages 9 in-memory `HWND` lists (`1–3` Left Monitor, `4–6` Center/Main Monitor, `7–9` Right Monitor) and toggles visibility via native `ShowWindow` calls. Switching workspaces on one monitor never touches or redraws the others.
- **Zero Animation Lag:** Window tiling is instantaneous (`0ms`) to prevent Desktop Window Manager (DWM) and Electron UI thread stalls.
- **Crash & Exit Safe:** Every exit path (`Ctrl+C`, tray exit, Windows shutdown, or unhandled exceptions) automatically restores all hidden windows so nothing is ever stranded invisibly.

---

## Layout & Workspace Model

### Per-Monitor Workspaces (`1–9`)

Monitors are automatically detected and sorted left-to-right:

- **Monitor 1 (Left):** Workspaces `1`, `2`, `3`
- **Monitor 2 (Center / Main):** Workspaces `4`, `5`, `6`
- **Monitor 3 (Right):** Workspaces `7`, `8`, `9`

### Deterministic `1 → 2 → 3 → 4` Auto-Tiling

1. **1 Window:** Native Fullscreen (`SW_MAXIMIZE`)
2. **2 Windows:** 50% Left / 50% Right split
3. **3 Windows:** 50% Left Master / 25% Top-Right / 25% Bottom-Right
4. **4 Windows:** 4 Quadrants (Top-Left, Bottom-Left, Top-Right, Bottom-Right)
5. **5+ Windows (Auto-Overflow):** Automatically overflows to the next available workspace on the same monitor and switches to it so no window ever shrinks below a quadrant.

### Automatic Game Mode & `F11` Monocle

- **System-Wide Game Detection:** Automatically detects fullscreen/borderless DirectX & Vulkan games via `SHQueryUserNotificationState`, borderless monitor bounds, and common game library paths.
- **Exclusive Game Workspace:** Launches games into a dedicated, single-window workspace on your main display (default `Workspace 5`), automatically evicting existing apps to sibling workspaces on that monitor and locking the workspace while the game is active.
- **Zero Overlay Interference:** Never calls `SetWindowPos` or resize flags on detected game windows, keeping Windows 11 Fullscreen Optimizations (FSO), Independent Flip, Xbox Game Bar, and NVIDIA overlays completely intact.
- **Monocle Mode (`F11`):** Toggles true fullscreen on the active window while hiding sibling windows in that workspace; pressing `F11` again restores all siblings and snaps them back into place.

---

## Keybindings

| Shortcut                      | Action                                                        |
| :---------------------------- | :------------------------------------------------------------ |
| `Win + 1..9`                  | Switch to workspace `1–9` on its assigned monitor             |
| `Win + Shift + 1..9`          | Move active window to workspace `1–9` (and its monitor)       |
| `Win + H / J / K / L`         | 2D spatial focus left / down / up / right across all monitors |
| `Win + Arrow Keys`            | 2D spatial focus (alternative to `HJKL`)                      |
| `Win + Shift + H / J / K / L` | Swap window slot spatially or teleport across monitor edges   |
| `Win + Shift + Arrows`        | Swap window slot / move across monitors (alternative)         |
| `Win + F`                     | Toggle workspace Monocle mode (hides sibling windows)         |
| `Win + Shift + Q`             | Close focused window (`WM_CLOSE`)                             |

---

## Configuration (`rules.ini`)

Place `rules.ini` in the same directory as `wwm.exe` (reloadable anytime via the system tray icon):

```ini
[Settings]
DefaultGameWorkspace = 5
MaxWindowsPerWorkspace = 4

[Rules]
; Route specific apps to workspaces on launch
chrome.exe = 1
Code.exe = 4
WindowsTerminal.exe = 4
Discord.exe = 7

; Optional manual overrides (:game = no resize, :ignore = skip popup/utility)
; customgame.exe = 5:game
SnippingTool.exe = :ignore
```

---

## Building from Source

### Prerequisites

- Windows 10/11 (x64)
- **Visual Studio 2022/2026 Build Tools** (C++20) or **MinGW-w64 (`g++`)**

### Compile

Run the included build script from PowerShell or Command Prompt:

```powershell
.\build.bat
```

Or compile manually with MSVC:

```powershell
cl /std:c++20 /EHsc /O2 /W3 /DUNICODE /D_UNICODE main.cpp /Fe:wwm.exe user32.lib dwmapi.lib gdi32.lib gdiplus.lib shell32.lib /link /SUBSYSTEM:WINDOWS
```

---

## License

MIT License — do whatever you want with it.
