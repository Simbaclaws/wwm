<p align="center"><img src="assets/wwm.png" width="96" alt="wwm icon"></p>

# wwm: Windows Workspace Manager

A small tiling window manager for Windows 11, written in Rust. It arranges your windows automatically, gives every monitor its own workspaces, and lets you do it all from the keyboard.

Inspired by `dwm` and Hyprland. It is a single `wwm.exe` that talks directly to the Win32 API and does not use Windows' virtual desktops.

- **Automatic tiling** for up to four windows per workspace
- **Nine workspaces**, divided over your monitors and switched independently
- **Workspace buttons on the taskbar** that show what is active and occupied
- **Vim-style navigation** between windows, across monitors
- **Short, smooth animations** when windows move and workspaces change
- **App rules** that send programs to a fixed workspace
- **Your windows come back** when wwm exits, crashes or is force-closed

## Getting started

wwm needs Windows 11. Download `wwm.exe` from the [releases page](https://github.com/Simbaclaws/wwm/releases), put it in a folder of its own and start it. The file is not signed, so Windows may show a SmartScreen warning the first time.

wwm has no main window. Once it runs, your open windows are tiled, numbered buttons appear at the left end of each taskbar, and the wwm icon appears in the system tray (possibly behind the `^` arrow).

To stop it, press `Win + Shift + Esc`, or right-click the tray icon and choose **Exit**. All hidden windows are put back on screen.

### Build it yourself

You need:

- [Rust](https://rustup.rs) with the default MSVC toolchain
- Visual Studio Build Tools with the **Desktop development with C++** workload, including the Windows SDK

```powershell
git clone https://github.com/Simbaclaws/wwm.git
cd wwm
cargo build --release
.\target\release\wwm.exe
```

### Start with Windows

Press `Win + R`, open `shell:startup`, and put a shortcut to `wwm.exe` there.

## Keyboard shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Win + 1..9` | Switch to a workspace |
| `Win + Shift + 1..9` | Move the focused window to a workspace |
| `Win + H / J / K / L` or `Win + Arrows` | Focus the window to the left / below / above / right |
| `Win + Shift + H / J / K / L` or `Win + Shift + Arrows` | Move the window in that direction (see [Moving windows](#moving-windows)) |
| `Win + F` | Toggle monocle: show only the focused window |
| `Win + Enter` | Open Windows Terminal |
| `Win + Shift + Q` | Close the focused window |
| `Win + Shift + Esc` | Exit wwm and restore all windows |

These replace the Windows shortcuts on the same keys while wwm is running.

> [!NOTE]
> Windows reserves `Win + L` for locking the PC. Use `Win + Right` instead.

### With the mouse

- **Click a workspace button** on the taskbar to switch to it.
- **Drag a window onto another** to swap them, or onto another monitor to move it there.

## How it works

### Workspaces

Monitors are ordered from left to right, and the nine workspaces are divided over them:

| Monitors | First | Second | Third |
| :--- | :--- | :--- | :--- |
| 1 | `1–9` | | |
| 2 | `1–5` | `6–9` | |
| 3 | `1–3` | `4–6` | `7–9` |

Switching a workspace only affects the monitor it belongs to. New windows open on the monitor your mouse is on, unless a rule says otherwise.

On the taskbar, the active workspace is blue, the dots count its windows, and a gold outline means monocle is on.

### Tiling

```text
 1 window        2 windows       3 windows       4 windows
┌───────────┐   ┌─────┬─────┐   ┌─────┬─────┐   ┌─────┬─────┐
│           │   │     │     │   │     │  2  │   │  1  │  3  │
│     1     │   │  1  │  2  │   │  1  ├─────┤   ├─────┼─────┤
│           │   │     │     │   │     │  3  │   │  2  │  4  │
└───────────┘   └─────┴─────┘   └─────┴─────┘   └─────┴─────┘
```

A fifth window goes to the next workspace with room, on the same monitor if possible. Minimized windows give up their place and are tiled again when you restore them.

### Moving windows

`Win + Shift` with a direction moves a window one place at a time. If there is another window in that direction on the same monitor, the two swap. At the edge of the monitor, the window crosses to the next one and shares the screen with the windows there. It enters on the side it came from: moving left, it lands on the right half, and pressing the shortcut again takes it to the left half.

### Fullscreen games

When wwm detects a fullscreen game, it switches to the game workspace and leaves the game itself alone: it is never tiled or resized. If a game is not recognized, add a `:game` rule for it.

## Configuration

Settings live in `rules.ini`, in the same folder as `wwm.exe`. The file is created on first start. After editing it, right-click the tray icon and choose **Reload rules.ini**. Changed rules apply to windows you open from then on.

```ini
[Settings]
DefaultGameWorkspace = 5
Gap = 6

[Rules]
chrome.exe = 1
Code.exe = 4
Discord.exe = 7
SnippingTool.exe = :ignore
mygame.exe = :game
```

| Setting | Default | Meaning |
| :--- | :--- | :--- |
| `DefaultGameWorkspace` | `5` | Workspace to switch to when a game starts (`1–9`) |
| `Gap` | `6` | Space around each window, in pixels |
| `ChangeTaskbarSetting` | wwm asks | `yes` or `no`: may wwm make each taskbar show only the windows on its own monitor? Used when wwm starts |

| Rule | Meaning |
| :--- | :--- |
| `app.exe = 4` | Open this app on workspace 4 |
| `app.exe = :ignore` | Never manage this app |
| `app.exe = :game` | Treat this app as a fullscreen game |

App names are not case-sensitive. Lines starting with `;` or `#` are comments.

## Troubleshooting

**There are two `wwm.exe` processes.** That is normal. The second one is a small helper that watches the first. If wwm is force-closed, the helper puts your hidden windows back on the first monitor. If wwm stops responding for about 15 seconds, the helper restarts it.

**Windows are still missing.** Hidden windows are parked off-screen. This happens if both processes were ended at once. Start wwm again, or bring the windows back without starting it:

```powershell
.\wwm.exe --rescue
```

**Some windows are not tiled.** Windows does not let a normal program move windows that run as administrator. Dialogs, tool windows and windows without a title bar are skipped on purpose.

**wwm stopped unexpectedly.** Crashes, forced closes and automatic restarts are written to `wwm.log`, next to `wwm.exe`.

## Uninstall

1. Exit wwm with `Win + Shift + Esc` or from the tray icon, so that all windows are put back.
2. If you made a startup shortcut, press `Win + R`, open `shell:startup` and delete it.
3. Delete `wwm.exe`, and the `rules.ini` and `wwm.log` files next to it.
4. If you let wwm change the taskbar setting, you can change it back under **Settings > Personalization > Taskbar > Taskbar behaviors**.

## Making a release

Set the new version in `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and commit both. Then push a tag with the same version, for example `v0.1.0`. GitHub Actions builds `wwm.exe` and publishes it as a release.

## Good to know

- wwm can change one Windows setting: showing taskbar buttons only on the monitor where the window is open. With more than one monitor it asks you first, and it remembers your answer in `rules.ini`. The setting stays changed after you close wwm.
- Workspaces are divided over at most three monitors.
- wwm used to be a C++ program. That version is still available in [the project history](https://github.com/Simbaclaws/wwm/tree/1f5ddce).

## Code signing policy

Releases are not signed yet. We plan to apply to [SignPath Foundation](https://signpath.org/), which signs open source projects for free.

- **Committer, reviewer and approver:** [Simbaclaws](https://github.com/Simbaclaws)
- Changes from other contributors are reviewed before they are merged.
- Releases are built from this repository by GitHub Actions. Once signing is active, every release is approved by hand before it is signed.

### Privacy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it. wwm listens to the keyboard to recognize its shortcuts, but does not store what you type.

## License

[MIT](LICENSE)
