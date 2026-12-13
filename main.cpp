#ifndef UNICODE
#define UNICODE
#endif
#ifndef _UNICODE
#define _UNICODE
#endif
#define NOMINMAX
#include <windows.h>
#include <shellapi.h>
#include <dwmapi.h>
#include <gdiplus.h>
#include <vector>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <algorithm>
#include <fstream>
#include <cwctype>
#include <cmath>
#include <csignal>

#pragma comment(lib, "user32.lib")
#pragma comment(lib, "dwmapi.lib")
#pragma comment(lib, "gdi32.lib")
#pragma comment(lib, "gdiplus.lib")
#pragma comment(lib, "shell32.lib")

#ifndef EVENT_OBJECT_CLOAKED
#define EVENT_OBJECT_CLOAKED 0x8017
#endif
#ifndef EVENT_OBJECT_UNCLOAKED
#define EVENT_OBJECT_UNCLOAKED 0x8018
#endif

#ifndef WM_UNIT_TEST
namespace {
#endif

constexpr int kMaxMonitors = 3;
constexpr int WORKSPACES_PER_MON = 3;
constexpr int TOTAL_WORKSPACES = kMaxMonitors * WORKSPACES_PER_MON; // 9
constexpr int MAX_WINDOWS_PER_WS = 4;

enum : UINT {
    WM_APP_SWITCH_WS      = WM_APP + 1,  // wParam = targetWs (0..8)
    WM_APP_MOVE_TO_WS     = WM_APP + 2,  // wParam = targetWs (0..8)
    WM_APP_FOCUS_DIR      = WM_APP + 3,  // wParam = Dir (0..3)
    WM_APP_MOVE_DIR       = WM_APP + 4,  // wParam = Dir (0..3)
    WM_APP_CLOSE_ACTIVE   = WM_APP + 5,
    WM_APP_TOGGLE_MONOCLE = WM_APP + 6,  // wParam = HWND
    WM_TRAYICON           = WM_APP + 100
};

enum : UINT_PTR {
    IDM_RELOAD_RULES      = 1001,
    IDM_EXIT              = 1002,
    TIMER_OVERLAY_SYNC    = 2001
};

enum class Dir : int {
    Left  = 0,
    Down  = 1,
    Up    = 2,
    Right = 3
};

struct MonitorInfo {
    HMONITOR hMon = nullptr;
    RECT workArea = {};
    RECT monitorRect = {};
    int activeWorkspace = 0; // 0-indexed (0..2 Mon 0, 3..5 Mon 1, 6..8 Mon 2)
};

struct AppRule {
    int workspace = -1; // 0-indexed (0..8), -1 if unspecified
    bool isGame = false;
    bool ignore = false;
};

std::vector<MonitorInfo> g_monitors;
std::vector<HWND> g_workspaces[TOTAL_WORKSPACES];
std::unordered_set<HWND> g_gameWindows;

bool g_monocle[TOTAL_WORKSPACES] = {};
HWND g_monocleHwnd[TOTAL_WORKSPACES] = {};
LONG_PTR g_monocleOrigStyle[TOTAL_WORKSPACES] = {};

std::unordered_map<std::wstring, AppRule> g_rules;
int g_defaultGameWorkspace = 4; // 0-indexed -> Workspace 5 (Main monitor center)

HWND g_hwndMain = nullptr;
HWND g_hwndOverlay = nullptr;
HINSTANCE g_hInstance = nullptr;

HHOOK g_kbHook = nullptr;
HWINEVENTHOOK g_winEventObj = nullptr;
HWINEVENTHOOK g_winEventCloak = nullptr;
HWINEVENTHOOK g_winEventMin = nullptr;
HWINEVENTHOOK g_winEventFg = nullptr;

NOTIFYICONDATAW g_nid = {};
HICON g_trayIcon = nullptr;
ULONG_PTR g_gdiplusToken = 0;
UINT g_wmTaskbarCreated = 0;

std::unordered_set<HWND> g_hiddenByUs;
bool g_suppressWinEventShow = false;
bool g_suppressStartMenu = false;
bool g_swallowedKeys[256] = {};

#ifdef WM_TEST_HARNESS
DWORD g_testOnlyPid = 0;
std::wstring g_testRulesPath;
HWND g_testFgHwnd = nullptr;

enum : UINT {
    WM_APP_TEST_SET_FG           = WM_APP + 200,
    WM_APP_TEST_GET_FG           = WM_APP + 201,
    WM_APP_TEST_GET_ACTIVE_WS    = WM_APP + 202,
    WM_APP_TEST_GET_WS_COUNT     = WM_APP + 203,
    WM_APP_TEST_IS_MONOCLE       = WM_APP + 204,
    WM_APP_TEST_IS_GAME          = WM_APP + 205,
    WM_APP_TEST_GET_OVERLAY_HWND = WM_APP + 206,
    WM_APP_TEST_CLICK_PILL       = WM_APP + 207,
    WM_APP_TEST_GET_MON_COUNT    = WM_APP + 208,
    WM_APP_TEST_GET_WS_AT        = WM_APP + 209
};
#endif

#ifdef WM_UNIT_TEST
std::wstring g_unitRulesPath;
std::wstring g_unitMockProcessPath;
QUERY_USER_NOTIFICATION_STATE g_unitMockQuns = QUNS_ACCEPTS_NOTIFICATIONS;
bool g_unitUseMockQuns = false;
bool g_unitMockKeys[256] = {};
HWND g_unitFgHwnd = nullptr;
bool IsKeyDown(int vk) { return (vk >= 0 && vk < 256 && g_unitMockKeys[vk]); }
#else
bool IsKeyDown(int vk) { return (GetAsyncKeyState(vk) & 0x8000) != 0; }
#endif

HWND GetActiveTargetWindow() {
#ifdef WM_TEST_HARNESS
    if (g_testOnlyPid != 0) {
        return g_testFgHwnd;
    }
#endif
#ifdef WM_UNIT_TEST
    if (g_unitFgHwnd != nullptr) {
        return g_unitFgHwnd;
    }
#endif
    return GetForegroundWindow();
}

RECT g_pillRects[TOTAL_WORKSPACES] = {};
int g_hoveredPill = -1;
bool g_trackingMouse = false;
RECT g_lastOverlayRect = {};

// Forward declarations
void UpdateOverlay();
void UpdateOverlayVisibility();
void TileWorkspace(int wsIdx);
void ExitMonocle(int wsIdx, bool retile);

// ---------------------------------------------------------------------------
// String & Process Helpers (Task 2)
// ---------------------------------------------------------------------------

std::wstring ToLower(std::wstring s) {
    for (wchar_t& ch : s) {
        ch = static_cast<wchar_t>(std::towlower(ch));
    }
    return s;
}

std::wstring Trim(const std::wstring& s) {
    size_t start = 0;
    while (start < s.size() && std::iswspace(s[start])) ++start;
    size_t end = s.size();
    while (end > start && std::iswspace(s[end - 1])) --end;
    return s.substr(start, end - start);
}

std::wstring GetProcessFullPath(HWND hwnd) {
#ifdef WM_UNIT_TEST
    if (!g_unitMockProcessPath.empty()) return g_unitMockProcessPath;
#endif
    if (!hwnd || !IsWindow(hwnd)) return L"";
    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (pid == 0 || pid == GetCurrentProcessId()) return L"";

    HANDLE hProc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!hProc) return L"";

    wchar_t buf[MAX_PATH * 2] = {};
    DWORD size = static_cast<DWORD>(std::size(buf));
    std::wstring path;
    if (QueryFullProcessImageNameW(hProc, 0, buf, &size)) {
        path.assign(buf, size);
    }
    CloseHandle(hProc);
    return path;
}

std::wstring GetProcessExeName(HWND hwnd) {
    std::wstring fullPath = GetProcessFullPath(hwnd);
    if (fullPath.empty()) return L"";
    size_t pos = fullPath.find_last_of(L"\\/");
    if (pos == std::wstring::npos) return fullPath;
    return fullPath.substr(pos + 1);
}

std::wstring GetRulesIniPath() {
#ifdef WM_UNIT_TEST
    if (!g_unitRulesPath.empty()) return g_unitRulesPath;
#endif
#ifdef WM_TEST_HARNESS
    if (!g_testRulesPath.empty()) return g_testRulesPath;
#endif
    wchar_t exePath[MAX_PATH * 2] = {};
    DWORD len = GetModuleFileNameW(nullptr, exePath, static_cast<DWORD>(std::size(exePath)));
    if (len > 0 && len < std::size(exePath)) {
        std::wstring dir(exePath, len);
        size_t pos = dir.find_last_of(L"\\/");
        if (pos != std::wstring::npos) {
            return dir.substr(0, pos + 1) + L"rules.ini";
        }
    }
    return L"rules.ini";
}

void LoadRules() {
    g_rules.clear();
    g_defaultGameWorkspace = 4; // Default Workspace 5 (0-indexed 4)

    std::ifstream file(GetRulesIniPath(), std::ios::binary);
    if (!file.is_open()) return;

    std::string raw((std::istreambuf_iterator<char>(file)), std::istreambuf_iterator<char>());
    if (raw.empty()) return;

    // Strip UTF-8 BOM if present
    if (raw.size() >= 3 &&
        static_cast<unsigned char>(raw[0]) == 0xEF &&
        static_cast<unsigned char>(raw[1]) == 0xBB &&
        static_cast<unsigned char>(raw[2]) == 0xBF) {
        raw.erase(0, 3);
    }

    int wlen = MultiByteToWideChar(CP_UTF8, 0, raw.data(), static_cast<int>(raw.size()), nullptr, 0);
    if (wlen <= 0) return;
    std::wstring content(static_cast<size_t>(wlen), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, raw.data(), static_cast<int>(raw.size()), content.data(), wlen);

    std::wstring section;
    size_t pos = 0;
    while (pos < content.size()) {
        size_t next = content.find(L'\n', pos);
        std::wstring line = (next == std::wstring::npos)
            ? content.substr(pos)
            : content.substr(pos, next - pos);
        pos = (next == std::wstring::npos) ? content.size() : next + 1;

        // Strip comments
        size_t semi = line.find(L';');
        if (semi != std::wstring::npos) line.resize(semi);
        size_t hash = line.find(L'#');
        if (hash != std::wstring::npos) line.resize(hash);
        line = Trim(line);
        if (line.empty()) continue;

        if (line.front() == L'[' && line.back() == L']') {
            section = ToLower(Trim(line.substr(1, line.size() - 2)));
            continue;
        }

        size_t eq = line.find(L'=');
        if (eq == std::wstring::npos) continue;

        std::wstring key = ToLower(Trim(line.substr(0, eq)));
        std::wstring val = ToLower(Trim(line.substr(eq + 1)));
        if (key.empty() || val.empty()) continue;

        if (key == L"defaultgameworkspace") {
            int ws = _wtoi(val.c_str());
            if (ws >= 1 && ws <= TOTAL_WORKSPACES) {
                g_defaultGameWorkspace = ws - 1;
            }
            continue;
        }

        if (section.empty() || section == L"rules") {
            AppRule rule;
            size_t colon = val.find(L':');
            std::wstring wsPart = (colon == std::wstring::npos) ? val : Trim(val.substr(0, colon));
            std::wstring flagPart = (colon == std::wstring::npos) ? L"" : Trim(val.substr(colon + 1));

            if (!wsPart.empty()) {
                int ws = _wtoi(wsPart.c_str());
                if (ws >= 1 && ws <= TOTAL_WORKSPACES) {
                    rule.workspace = ws - 1;
                }
            }
            if (flagPart == L"ignore") {
                rule.ignore = true;
            } else if (flagPart == L"game") {
                rule.isGame = true;
            }
            g_rules[key] = rule;
        }
    }
}

const AppRule* FindRuleForWindow(HWND hwnd) {
    std::wstring exe = ToLower(GetProcessExeName(hwnd));
    if (exe.empty()) return nullptr;
    auto it = g_rules.find(exe);
    if (it == g_rules.end()) return nullptr;
    return &it->second;
}

// ---------------------------------------------------------------------------
// Workspace Lookup & Window Classification (Tasks 2 & 6)
// ---------------------------------------------------------------------------

int FindWindowWorkspace(HWND hwnd) {
    if (!hwnd) return -1;
    for (int i = 0; i < TOTAL_WORKSPACES; ++i) {
        if (std::find(g_workspaces[i].begin(), g_workspaces[i].end(), hwnd) != g_workspaces[i].end()) {
            return i;
        }
    }
    return -1;
}

bool IsMonocleHwnd(HWND hwnd) {
    if (!hwnd) return false;
    for (int i = 0; i < TOTAL_WORKSPACES; ++i) {
        if (g_monocle[i] && g_monocleHwnd[i] == hwnd) return true;
    }
    return false;
}

bool IsShellClass(HWND hwnd) {
    wchar_t className[256] = {};
    if (!GetClassNameW(hwnd, className, static_cast<int>(std::size(className)))) return false;
    return wcscmp(className, L"Progman") == 0 ||
           wcscmp(className, L"WorkerW") == 0 ||
           wcscmp(className, L"Shell_TrayWnd") == 0 ||
           wcscmp(className, L"Shell_SecondaryTrayWnd") == 0 ||
           wcscmp(className, L"Windows.UI.Core.CoreWindow") == 0 ||
           wcscmp(className, L"TopLevelWindowForOverflowXamlIsland") == 0 ||
           wcscmp(className, L"Xaml_WindowedPopupClass") == 0 ||
           wcscmp(className, L"NotifyIconOverflowWindow") == 0 ||
           wcscmp(className, L"MultitaskingViewFrame") == 0 ||
           wcscmp(className, L"ForegroundStaging") == 0;
}

bool IsGameWindow(HWND hwnd) {
    if (!hwnd || !IsWindow(hwnd)) return false;
    if (hwnd == g_hwndMain || hwnd == g_hwndOverlay) return false;
    if (IsMonocleHwnd(hwnd)) return false;
    if (g_gameWindows.find(hwnd) != g_gameWindows.end()) return true;
    if (IsShellClass(hwnd)) return false;

    // Optional manual overrides from rules.ini
    if (const AppRule* rule = FindRuleForWindow(hwnd)) {
        if (rule->ignore) return false;
        if (rule->isGame) return true;
    }

    // (a) D3D exclusive/fullscreen notification state while foreground
#ifdef WM_UNIT_TEST
    if (g_unitUseMockQuns && g_unitMockQuns == QUNS_RUNNING_D3D_FULL_SCREEN) {
        return true;
    }
#endif
    QUERY_USER_NOTIFICATION_STATE quns = QUNS_ACCEPTS_NOTIFICATIONS;
    if (GetActiveTargetWindow() == hwnd && SUCCEEDED(SHQueryUserNotificationState(&quns))) {
        if (quns == QUNS_RUNNING_D3D_FULL_SCREEN) {
            return true;
        }
    }

    RECT winRect = {};
    if (!GetWindowRect(hwnd, &winRect)) return false;

    // (b) Borderless window covering full monitor rect
    LONG style = GetWindowLongW(hwnd, GWL_STYLE);
    if (!(style & WS_CAPTION)) {
        HMONITOR hMon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        MONITORINFO mi = { sizeof(mi) };
        if (GetMonitorInfoW(hMon, &mi) && EqualRect(&winRect, &mi.rcMonitor)) {
            return true;
        }
    }

    // (c) Executable path inside common game library folders & >= 800x600
    int width = winRect.right - winRect.left;
    int height = winRect.bottom - winRect.top;
    if (width >= 800 && height >= 600) {
        std::wstring fullPath = ToLower(GetProcessFullPath(hwnd));
        if (!fullPath.empty()) {
            static constexpr const wchar_t* kGameDirs[] = {
                L"\\steamapps\\common\\",
                L"\\epic games\\",
                L"\\xboxgames\\",
                L"\\riot games\\",
                L"\\gog galaxy\\"
            };
            for (const wchar_t* dir : kGameDirs) {
                if (fullPath.find(dir) != std::wstring::npos) {
                    return true;
                }
            }
        }
    }

    return false;
}

bool IsWindowCloaked(HWND hwnd) {
    BOOL cloaked = FALSE;
    if (SUCCEEDED(DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &cloaked, sizeof(cloaked)))) {
        return cloaked != FALSE;
    }
    return false;
}

bool IsInvisibleLayeredWindow(HWND hwnd, LONG exStyle) {
    if (!(exStyle & WS_EX_LAYERED)) return false;
    BYTE alpha = 255;
    DWORD flags = 0;
    if (GetLayeredWindowAttributes(hwnd, nullptr, &alpha, &flags)) {
        if ((flags & LWA_ALPHA) && alpha == 0) return true;
    }
    return false;
}

void HideWindowInternal(HWND hwnd) {
    if (!hwnd || !IsWindow(hwnd)) return;
    g_hiddenByUs.insert(hwnd);
    if (IsWindowVisible(hwnd)) {
        ShowWindow(hwnd, SW_HIDE);
    }
}

void ShowWindowInternal(HWND hwnd) {
    if (!hwnd || !IsWindow(hwnd)) return;
    g_hiddenByUs.erase(hwnd);
    if (!IsWindowVisible(hwnd)) {
        g_suppressWinEventShow = true;
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        g_suppressWinEventShow = false;
    }
}

bool IsManageableWindow(HWND hwnd) {
    if (!hwnd || !IsWindow(hwnd) || !IsWindowVisible(hwnd)) return false;
    if (hwnd == g_hwndMain || hwnd == g_hwndOverlay) return false;

    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (pid == 0 || pid == GetCurrentProcessId()) return false;
#ifdef WM_TEST_HARNESS
    if (g_testOnlyPid != 0 && pid != g_testOnlyPid) return false;
#endif

    LONG style = GetWindowLongW(hwnd, GWL_STYLE);
    if (style & WS_CHILD) return false;

    LONG exStyle = GetWindowLongW(hwnd, GWL_EXSTYLE);
    if (exStyle & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT)) return false;
    if (GetWindow(hwnd, GW_OWNER) != nullptr) return false;

    // Skip cloaked UWP/system windows and alpha=0 layered ghost windows
    if (IsWindowCloaked(hwnd)) return false;
    if (IsInvisibleLayeredWindow(hwnd, exStyle)) return false;

    if (IsShellClass(hwnd)) return false;

    const AppRule* rule = FindRuleForWindow(hwnd);
    if (rule && rule->ignore) return false;

    // Explicit :game rules pass even if launched at a small initial size
    if (rule && rule->isGame) return true;

    // Ignore frameless/titleless helper windows unless auto-detected as a game
    bool game = IsGameWindow(hwnd);
    if (!game) {
        if (!(style & WS_CAPTION) && !(style & WS_THICKFRAME)) return false;
        if (GetWindowTextLengthW(hwnd) == 0 && !(style & WS_MAXIMIZEBOX)) return false;
    }

    // Ignore tiny popups and splash screens (when not minimized)
    if (!IsIconic(hwnd)) {
        RECT r = {};
        if (!GetWindowRect(hwnd, &r)) return false;
        int width = r.right - r.left;
        int height = r.bottom - r.top;
        if (width < 250 || height < 200) return false;
    }

    return true;
}

// ---------------------------------------------------------------------------
// Safety & Restore (Task 4 & Task 6)
// ---------------------------------------------------------------------------

void RestoreAllWindows() {
    g_suppressWinEventShow = true;
    for (int i = 0; i < TOTAL_WORKSPACES; ++i) {
        if (g_monocle[i] && g_monocleHwnd[i] && IsWindow(g_monocleHwnd[i]) && g_monocleOrigStyle[i] != 0) {
            SetWindowLongPtrW(g_monocleHwnd[i], GWL_STYLE, g_monocleOrigStyle[i]);
            SetWindowPos(g_monocleHwnd[i], nullptr, 0, 0, 0, 0,
                         SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            g_monocle[i] = false;
            g_monocleHwnd[i] = nullptr;
            g_monocleOrigStyle[i] = 0;
        }
        for (HWND hwnd : g_workspaces[i]) {
            g_hiddenByUs.erase(hwnd);
            if (IsWindow(hwnd) && !IsWindowVisible(hwnd)) {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }
    g_suppressWinEventShow = false;
}

LONG WINAPI UnhandledExceptionHandler(EXCEPTION_POINTERS*) {
    RestoreAllWindows();
    return EXCEPTION_CONTINUE_SEARCH;
}

void SignalHandler(int) {
    RestoreAllWindows();
}

// ---------------------------------------------------------------------------
// Monitors & Tiling (Task 3, Task 5, Task 6, Task 7)
// ---------------------------------------------------------------------------

BOOL CALLBACK MonitorEnumProc(HMONITOR hMon, HDC, LPRECT, LPARAM lParam) {
    auto* list = reinterpret_cast<std::vector<MonitorInfo>*>(lParam);
    MONITORINFO mi = { sizeof(mi) };
    if (GetMonitorInfoW(hMon, &mi)) {
        MonitorInfo info;
        info.hMon = hMon;
        info.workArea = mi.rcWork;
        info.monitorRect = mi.rcMonitor;
        info.activeWorkspace = 0;
        list->push_back(info);
    }
    return TRUE;
}

void InitMonitors(bool preserveActive = false) {
    int prevActive[kMaxMonitors] = { 0, 3, 6 };
    if (preserveActive) {
        for (size_t i = 0; i < g_monitors.size() && i < kMaxMonitors; ++i) {
            prevActive[i] = g_monitors[i].activeWorkspace;
        }
    }

    std::vector<MonitorInfo> detected;
    EnumDisplayMonitors(nullptr, nullptr, MonitorEnumProc, reinterpret_cast<LPARAM>(&detected));
    std::sort(detected.begin(), detected.end(), [](const MonitorInfo& a, const MonitorInfo& b) {
        if (a.workArea.left != b.workArea.left) return a.workArea.left < b.workArea.left;
        return a.workArea.top < b.workArea.top;
    });

    if (detected.size() > kMaxMonitors) {
        detected.resize(kMaxMonitors);
    }

    g_monitors = std::move(detected);
    for (size_t i = 0; i < g_monitors.size(); ++i) {
        int base = static_cast<int>(i) * WORKSPACES_PER_MON;
        if (preserveActive && prevActive[i] >= base && prevActive[i] < base + WORKSPACES_PER_MON) {
            g_monitors[i].activeWorkspace = prevActive[i];
        } else {
            g_monitors[i].activeWorkspace = base;
        }
    }
}

int GetMonitorIndexForWindow(HWND hwnd) {
    if (g_monitors.empty()) return 0;
    HMONITOR hMon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    for (size_t i = 0; i < g_monitors.size(); ++i) {
        if (g_monitors[i].hMon == hMon) return static_cast<int>(i);
    }
    return 0;
}

void FocusWindow(HWND hwnd) {
    if (!hwnd || !IsWindow(hwnd) || IsIconic(hwnd)) return;
#ifdef WM_TEST_HARNESS
    if (g_testOnlyPid != 0) {
        g_testFgHwnd = hwnd;
        UpdateOverlayVisibility();
        return;
    }
#endif
    HWND fg = GetForegroundWindow();
    if (fg == hwnd) return;

    if (SetForegroundWindow(hwnd) && GetForegroundWindow() == hwnd) {
        return;
    }

    DWORD fgThread = fg ? GetWindowThreadProcessId(fg, nullptr) : 0;
    DWORD curThread = GetCurrentThreadId();
    if (fgThread != 0 && fgThread != curThread && (!fg || !IsHungAppWindow(fg))) {
        AttachThreadInput(curThread, fgThread, TRUE);
        SetForegroundWindow(hwnd);
        BringWindowToTop(hwnd);
        AttachThreadInput(curThread, fgThread, FALSE);
    } else {
        SetForegroundWindow(hwnd);
        BringWindowToTop(hwnd);
    }
}

void SetWindowPosClean(HWND hwnd, RECT target) {
    if (!hwnd || !IsWindow(hwnd) || IsIconic(hwnd) || !IsWindowVisible(hwnd)) return;
    if (g_gameWindows.find(hwnd) != g_gameWindows.end() || IsGameWindow(hwnd)) return;

    if (IsZoomed(hwnd)) {
        ShowWindow(hwnd, SW_RESTORE);
    }

    RECT rect = {};
    RECT frame = {};
    if (GetWindowRect(hwnd, &rect) &&
        SUCCEEDED(DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &frame, sizeof(frame)))) {
        int leftOffset = frame.left - rect.left;
        int topOffset = frame.top - rect.top;
        int rightOffset = rect.right - frame.right;
        int bottomOffset = rect.bottom - frame.bottom;

        target.left -= leftOffset;
        target.top -= topOffset;
        target.right += rightOffset;
        target.bottom += bottomOffset;
    }

    SetWindowPos(hwnd, nullptr, target.left, target.top,
                 target.right - target.left, target.bottom - target.top,
                 SWP_NOZORDER | SWP_NOACTIVATE);
}

void CleanDeadHandles(int wsIdx) {
    auto& list = g_workspaces[wsIdx];
    list.erase(std::remove_if(list.begin(), list.end(), [](HWND h) {
        return !IsWindow(h);
    }), list.end());

    for (auto it = g_gameWindows.begin(); it != g_gameWindows.end();) {
        if (!IsWindow(*it)) {
            it = g_gameWindows.erase(it);
        } else {
            ++it;
        }
    }
    for (auto it = g_hiddenByUs.begin(); it != g_hiddenByUs.end();) {
        if (!IsWindow(*it)) {
            it = g_hiddenByUs.erase(it);
        } else {
            ++it;
        }
    }
}

void TileWorkspace(int wsIdx) {
    if (wsIdx < 0 || wsIdx >= TOTAL_WORKSPACES) return;
    int monIdx = wsIdx / WORKSPACES_PER_MON;
    if (monIdx >= static_cast<int>(g_monitors.size())) return;

    CleanDeadHandles(wsIdx);

    if (g_monocle[wsIdx]) {
        if (!g_monocleHwnd[wsIdx] || !IsWindow(g_monocleHwnd[wsIdx]) ||
            FindWindowWorkspace(g_monocleHwnd[wsIdx]) != wsIdx) {
            ExitMonocle(wsIdx, false);
        } else {
            return; // Monocle active: leave fullscreened window untouched
        }
    }

    if (g_monitors[monIdx].activeWorkspace != wsIdx) return;

    // Exclude minimized, cloaked, and game windows from tiling geometry
    std::vector<HWND> tileList;
    tileList.reserve(g_workspaces[wsIdx].size());
    for (HWND h : g_workspaces[wsIdx]) {
        if (!IsWindow(h) || !IsWindowVisible(h) || IsIconic(h) || IsWindowCloaked(h)) continue;
        if (g_gameWindows.find(h) != g_gameWindows.end() || IsGameWindow(h)) {
            g_gameWindows.insert(h);
            continue;
        }
        tileList.push_back(h);
    }

    if (tileList.empty()) return;

    RECT wa = g_monitors[monIdx].workArea;
    int width = wa.right - wa.left;
    int height = wa.bottom - wa.top;
    int halfW = width / 2;
    int halfH = height / 2;

    if (tileList.size() == 1) {
        SetWindowPosClean(tileList[0], wa);
    } else if (tileList.size() == 2) {
        SetWindowPosClean(tileList[0], { wa.left, wa.top, wa.left + halfW, wa.bottom });
        SetWindowPosClean(tileList[1], { wa.left + halfW, wa.top, wa.right, wa.bottom });
    } else if (tileList.size() == 3) {
        SetWindowPosClean(tileList[0], { wa.left, wa.top, wa.left + halfW, wa.bottom });
        SetWindowPosClean(tileList[1], { wa.left + halfW, wa.top, wa.right, wa.top + halfH });
        SetWindowPosClean(tileList[2], { wa.left + halfW, wa.top + halfH, wa.right, wa.bottom });
    } else {
        // 4 quadrants: Top-Left, Bottom-Left, Top-Right, Bottom-Right (+ overflow stacked in Bottom-Right)
        SetWindowPosClean(tileList[0], { wa.left, wa.top, wa.left + halfW, wa.top + halfH });
        SetWindowPosClean(tileList[1], { wa.left, wa.top + halfH, wa.left + halfW, wa.bottom });
        SetWindowPosClean(tileList[2], { wa.left + halfW, wa.top, wa.right, wa.top + halfH });
        RECT bottomRight = { wa.left + halfW, wa.top + halfH, wa.right, wa.bottom };
        for (size_t i = 3; i < tileList.size(); ++i) {
            SetWindowPosClean(tileList[i], bottomRight);
        }
    }
}

void RemoveFromAllWorkspaces(HWND hwnd) {
    for (int i = 0; i < TOTAL_WORKSPACES; ++i) {
        auto& v = g_workspaces[i];
        v.erase(std::remove(v.begin(), v.end(), hwnd), v.end());
    }
}

// ---------------------------------------------------------------------------
// F11 Monocle Mode (Task 6)
// ---------------------------------------------------------------------------

void ExitMonocle(int wsIdx, bool retile) {
    if (wsIdx < 0 || wsIdx >= TOTAL_WORKSPACES || !g_monocle[wsIdx]) return;

    HWND mHwnd = g_monocleHwnd[wsIdx];
    LONG_PTR origStyle = g_monocleOrigStyle[wsIdx];

    g_monocle[wsIdx] = false;
    g_monocleHwnd[wsIdx] = nullptr;
    g_monocleOrigStyle[wsIdx] = 0;

    if (mHwnd && IsWindow(mHwnd) && origStyle != 0) {
        SetWindowLongPtrW(mHwnd, GWL_STYLE, origStyle);
        SetWindowPos(mHwnd, nullptr, 0, 0, 0, 0,
                     SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }

    int monIdx = wsIdx / WORKSPACES_PER_MON;
    bool isActiveWs = (monIdx < static_cast<int>(g_monitors.size()) &&
                       g_monitors[monIdx].activeWorkspace == wsIdx);

    if (isActiveWs) {
        for (HWND sib : g_workspaces[wsIdx]) {
            if (IsWindow(sib) && !IsIconic(sib)) {
                ShowWindowInternal(sib);
            }
        }
        if (retile) {
            TileWorkspace(wsIdx);
            if (mHwnd && IsWindow(mHwnd) && !IsIconic(mHwnd)) {
                FocusWindow(mHwnd);
            }
        }
    }
    UpdateOverlay();
}

void ToggleMonocle(HWND targetHwnd) {
    HWND hwnd = (targetHwnd && IsWindow(targetHwnd)) ? targetHwnd : GetActiveTargetWindow();
    if (!hwnd || !IsWindow(hwnd)) return;

    int wsIdx = FindWindowWorkspace(hwnd);
    if (wsIdx == -1) return;

    int monIdx = wsIdx / WORKSPACES_PER_MON;
    if (monIdx >= static_cast<int>(g_monitors.size())) return;
    if (g_monitors[monIdx].activeWorkspace != wsIdx) return;

    // Never touch game windows
    if (g_gameWindows.find(hwnd) != g_gameWindows.end() || IsGameWindow(hwnd)) return;

    if (g_monocle[wsIdx]) {
        ExitMonocle(wsIdx, true);
        return;
    }

    // Enter monocle mode
    g_monocle[wsIdx] = true;
    g_monocleHwnd[wsIdx] = hwnd;
    g_monocleOrigStyle[wsIdx] = GetWindowLongPtrW(hwnd, GWL_STYLE);

    for (HWND sib : g_workspaces[wsIdx]) {
        if (sib != hwnd && IsWindow(sib)) {
            HideWindowInternal(sib);
        }
    }

    if (IsZoomed(hwnd)) {
        ShowWindow(hwnd, SW_RESTORE);
    }

    RECT monRect = g_monitors[monIdx].monitorRect;
    LONG_PTR newStyle = g_monocleOrigStyle[wsIdx] & ~(static_cast<LONG_PTR>(WS_CAPTION | WS_THICKFRAME));
    SetWindowLongPtrW(hwnd, GWL_STYLE, newStyle);
    SetWindowPos(hwnd, HWND_TOP,
                 monRect.left, monRect.top,
                 monRect.right - monRect.left, monRect.bottom - monRect.top,
                 SWP_FRAMECHANGED | SWP_SHOWWINDOW);
    FocusWindow(hwnd);
    UpdateOverlay();
}

// ---------------------------------------------------------------------------
// Workspace Switching & Window Routing (Tasks 2, 5, 6)
// ---------------------------------------------------------------------------

void SwitchWorkspace(int targetWs) {
    if (targetWs < 0 || targetWs >= TOTAL_WORKSPACES) return;
    int monIdx = targetWs / WORKSPACES_PER_MON;
    if (monIdx >= static_cast<int>(g_monitors.size())) return;

    int prevWs = g_monitors[monIdx].activeWorkspace;
    if (prevWs == targetWs) return;

    if (g_monocle[prevWs]) {
        ExitMonocle(prevWs, false);
    }

    for (HWND hwnd : g_workspaces[prevWs]) {
        if (IsWindow(hwnd)) {
            HideWindowInternal(hwnd);
        }
    }

    g_monitors[monIdx].activeWorkspace = targetWs;
    CleanDeadHandles(targetWs);

    for (HWND hwnd : g_workspaces[targetWs]) {
        if (IsWindow(hwnd) && !IsIconic(hwnd) && !IsWindowCloaked(hwnd)) {
            ShowWindowInternal(hwnd);
        }
    }

    TileWorkspace(targetWs);

    // Focus the first visible window in the switched workspace
    for (HWND hwnd : g_workspaces[targetWs]) {
        if (IsWindow(hwnd) && IsWindowVisible(hwnd) && !IsIconic(hwnd) && !IsWindowCloaked(hwnd)) {
            FocusWindow(hwnd);
            break;
        }
    }

    UpdateOverlay();
}

bool HasGameWindow(int wsIdx) {
    if (wsIdx < 0 || wsIdx >= TOTAL_WORKSPACES) return false;
    CleanDeadHandles(wsIdx);
    for (HWND h : g_workspaces[wsIdx]) {
        if (g_gameWindows.find(h) != g_gameWindows.end() || IsGameWindow(h)) {
            g_gameWindows.insert(h);
            return true;
        }
    }
    return false;
}

bool IsWorkspaceAtCapacity(int wsIdx) {
    if (HasGameWindow(wsIdx)) return true; // 1/1 exclusive lock while a game is active
    return static_cast<int>(g_workspaces[wsIdx].size()) >= MAX_WINDOWS_PER_WS;
}

int FindAvailableSiblingWorkspace(int monIdx, int excludeWs, bool allowFullFallback) {
    if (monIdx < 0 || monIdx >= static_cast<int>(g_monitors.size())) return -1;
    int base = monIdx * WORKSPACES_PER_MON;

    for (int i = 0; i < WORKSPACES_PER_MON; ++i) {
        int cand = base + i;
        if (cand == excludeWs) continue;
        if (!IsWorkspaceAtCapacity(cand)) {
            return cand;
        }
    }

    if (allowFullFallback) {
        int bestWs = -1;
        size_t minCount = static_cast<size_t>(-1);
        for (int i = 0; i < WORKSPACES_PER_MON; ++i) {
            int cand = base + i;
            if (cand == excludeWs) continue;
            if (!HasGameWindow(cand) && g_workspaces[cand].size() < minCount) {
                minCount = g_workspaces[cand].size();
                bestWs = cand;
            }
        }
        if (bestWs != -1) return bestWs;

        for (int i = 0; i < WORKSPACES_PER_MON; ++i) {
            int cand = base + i;
            if (cand != excludeWs) return cand;
        }
    }
    return -1;
}

void MoveWindowToWorkspace(int targetWs) {
    if (targetWs < 0 || targetWs >= TOTAL_WORKSPACES) return;
    int monIdx = targetWs / WORKSPACES_PER_MON;
    if (monIdx >= static_cast<int>(g_monitors.size())) return;

    HWND hwnd = GetActiveTargetWindow();
    if (!hwnd || !IsWindow(hwnd)) return;
    if (hwnd == g_hwndMain || hwnd == g_hwndOverlay || IsShellClass(hwnd)) return;

    bool isGame = (g_gameWindows.find(hwnd) != g_gameWindows.end()) || IsGameWindow(hwnd);
    if (isGame) g_gameWindows.insert(hwnd);

    // Enforce 1/1 lock: non-game windows cannot enter a workspace with an active game
    if (!isGame && HasGameWindow(targetWs)) {
        int sib = FindAvailableSiblingWorkspace(monIdx, targetWs, true);
        if (sib != -1) targetWs = sib;
    }

    int oldWs = FindWindowWorkspace(hwnd);
    if (oldWs == targetWs) return;

    if (oldWs != -1 && g_monocle[oldWs]) {
        ExitMonocle(oldWs, false);
    }
    if (g_monocle[targetWs]) {
        ExitMonocle(targetWs, false);
    }

    RemoveFromAllWorkspaces(hwnd);
    // Enter on the side we are coming from when moving across monitors
    if (oldWs != -1 && (oldWs / WORKSPACES_PER_MON) < monIdx) {
        g_workspaces[targetWs].insert(g_workspaces[targetWs].begin(), hwnd);
    } else {
        g_workspaces[targetWs].push_back(hwnd);
    }

    if (oldWs != -1) {
        TileWorkspace(oldWs);
    }

    if (g_monitors[monIdx].activeWorkspace == targetWs) {
        ShowWindowInternal(hwnd);
        if (!isGame) {
            TileWorkspace(targetWs);
        }
        FocusWindow(hwnd);
    } else {
        HideWindowInternal(hwnd);
        // Focus remaining window on old workspace if available
        if (oldWs != -1 && oldWs / WORKSPACES_PER_MON < static_cast<int>(g_monitors.size())) {
            int oldMon = oldWs / WORKSPACES_PER_MON;
            if (g_monitors[oldMon].activeWorkspace == oldWs) {
                for (HWND h : g_workspaces[oldWs]) {
                    if (IsWindow(h) && IsWindowVisible(h) && !IsIconic(h)) {
                        FocusWindow(h);
                        break;
                    }
                }
            }
        }
    }

    UpdateOverlay();
}

void AssignNewWindow(HWND hwnd, bool allowSwitch) {
    if (!hwnd || !IsWindow(hwnd)) return;
    if (FindWindowWorkspace(hwnd) != -1) return;
    if (!IsManageableWindow(hwnd)) return;

    bool isGame = IsGameWindow(hwnd);
    if (isGame) g_gameWindows.insert(hwnd);

    int targetWs = -1;
    if (const AppRule* rule = FindRuleForWindow(hwnd)) {
        if (rule->workspace != -1) {
            targetWs = rule->workspace;
        }
    }

    if (targetWs == -1 && isGame) {
        targetWs = g_defaultGameWorkspace;
    }

    if (targetWs == -1) {
        int monIdx = GetMonitorIndexForWindow(hwnd);
        targetWs = g_monitors[monIdx].activeWorkspace;
    }

    int monIdx = targetWs / WORKSPACES_PER_MON;
    if (monIdx >= static_cast<int>(g_monitors.size())) {
        monIdx = 0;
        targetWs = isGame ? (targetWs % WORKSPACES_PER_MON) : g_monitors[0].activeWorkspace;
    }

    CleanDeadHandles(targetWs);

    if (isGame) {
        // Task 6: Exclusive single-window game workspace on target monitor
        if (g_monocle[targetWs]) {
            ExitMonocle(targetWs, false);
        }

        // 1. Evict all non-game windows from targetWs to sibling workspaces on the same monitor
        std::vector<HWND> toEvict;
        for (HWND h : g_workspaces[targetWs]) {
            if (!IsWindow(h)) continue;
            if (g_gameWindows.find(h) == g_gameWindows.end() && !IsGameWindow(h)) {
                toEvict.push_back(h);
            }
        }

        std::vector<int> touchedDestWs;
        for (HWND ev : toEvict) {
            int destWs = FindAvailableSiblingWorkspace(monIdx, targetWs, true);
            if (destWs == -1 || destWs == targetWs) continue;
            if (g_monocle[destWs]) {
                ExitMonocle(destWs, false);
            }
            g_workspaces[destWs].push_back(ev);
            if (std::find(touchedDestWs.begin(), touchedDestWs.end(), destWs) == touchedDestWs.end()) {
                touchedDestWs.push_back(destWs);
            }
            if (g_monitors[monIdx].activeWorkspace != destWs) {
                HideWindowInternal(ev);
            } else {
                ShowWindowInternal(ev);
            }
        }

        for (int destWs : touchedDestWs) {
            if (g_monitors[monIdx].activeWorkspace == destWs) {
                TileWorkspace(destWs);
            }
        }

        // 2. Place game as the sole window in targetWs and switch immediately
        g_workspaces[targetWs].clear();
        g_workspaces[targetWs].push_back(hwnd);

        if (allowSwitch || GetActiveTargetWindow() == hwnd) {
            if (g_monitors[monIdx].activeWorkspace != targetWs) {
                SwitchWorkspace(targetWs);
            } else {
                FocusWindow(hwnd);
                UpdateOverlay();
            }
        } else if (g_monitors[monIdx].activeWorkspace != targetWs) {
            HideWindowInternal(hwnd);
            UpdateOverlay();
        } else {
            UpdateOverlay();
        }
        return;
    }

    // Non-game window: enforce 1/1 game workspace lock & Task 5 4-window auto-overflow
    bool targetHasGame = HasGameWindow(targetWs);
    bool overflowSwitched = false;

    if (targetHasGame) {
        // Locked by an active game: route to sibling workspace without pulling focus out of an active game
        int sibWs = FindAvailableSiblingWorkspace(monIdx, targetWs, true);
        if (sibWs != -1) {
            targetWs = sibWs;
            if (allowSwitch &&
                !HasGameWindow(g_monitors[monIdx].activeWorkspace) &&
                g_monitors[monIdx].activeWorkspace != targetWs) {
                overflowSwitched = true;
            }
        }
    } else if (static_cast<int>(g_workspaces[targetWs].size()) >= MAX_WINDOWS_PER_WS) {
        int sibWs = FindAvailableSiblingWorkspace(monIdx, targetWs, false);
        if (sibWs != -1) {
            targetWs = sibWs;
            if (allowSwitch && g_monitors[monIdx].activeWorkspace != targetWs) {
                overflowSwitched = true;
            }
        }
    }

    if (g_monocle[targetWs]) {
        ExitMonocle(targetWs, false);
    }

    g_workspaces[targetWs].push_back(hwnd);

    if (overflowSwitched) {
        SwitchWorkspace(targetWs);
        FocusWindow(hwnd);
        return;
    }

    if (g_monitors[monIdx].activeWorkspace == targetWs) {
        TileWorkspace(targetWs);
    } else {
        HideWindowInternal(hwnd);
    }

    UpdateOverlay();
}

// ---------------------------------------------------------------------------
// True 2D Spatial Focus & Movement (Task 1)
// ---------------------------------------------------------------------------

bool GetWindowCenter(HWND hwnd, POINT& pt) {
    RECT r = {};
    if (!GetWindowRect(hwnd, &r)) return false;
    pt.x = (r.left + r.right) / 2;
    pt.y = (r.top + r.bottom) / 2;
    return true;
}

bool ScoreDirectionalCandidate(POINT from, POINT to, Dir dir, double& outScore) {
    int dx = to.x - from.x;
    int dy = to.y - from.y;
    int primary = 0;
    int secondary = 0;

    switch (dir) {
    case Dir::Left:
        if (dx >= 0) return false;
        primary = -dx;
        secondary = std::abs(dy);
        break;
    case Dir::Right:
        if (dx <= 0) return false;
        primary = dx;
        secondary = std::abs(dy);
        break;
    case Dir::Up:
        if (dy >= 0) return false;
        primary = -dy;
        secondary = std::abs(dx);
        break;
    case Dir::Down:
        if (dy <= 0) return false;
        primary = dy;
        secondary = std::abs(dx);
        break;
    }

    outScore = static_cast<double>(primary) + 2.5 * static_cast<double>(secondary);
    return true;
}

void FocusDirection(Dir dir) {
    std::vector<HWND> visible;
    for (size_t m = 0; m < g_monitors.size(); ++m) {
        int ws = g_monitors[m].activeWorkspace;
        CleanDeadHandles(ws);
        for (HWND h : g_workspaces[ws]) {
            if (IsWindow(h) && IsWindowVisible(h) && !IsIconic(h) && !IsWindowCloaked(h)) {
                visible.push_back(h);
            }
        }
    }
    if (visible.empty()) return;

    HWND fg = GetActiveTargetWindow();
    POINT fgCenter = {};
    if (!fg || std::find(visible.begin(), visible.end(), fg) == visible.end() || !GetWindowCenter(fg, fgCenter)) {
        FocusWindow(visible[0]);
        return;
    }

    HWND best = nullptr;
    double bestScore = 1e18;
    for (HWND cand : visible) {
        if (cand == fg) continue;
        POINT candCenter = {};
        if (!GetWindowCenter(cand, candCenter)) continue;
        double score = 0.0;
        if (ScoreDirectionalCandidate(fgCenter, candCenter, dir, score)) {
            if (score < bestScore) {
                bestScore = score;
                best = cand;
            }
        }
    }

    if (best) {
        FocusWindow(best);
    }
}

void MoveDirection(Dir dir) {
    HWND fg = GetActiveTargetWindow();
    if (!fg || !IsWindow(fg) || IsIconic(fg)) return;

    int curWs = FindWindowWorkspace(fg);
    if (curWs == -1) return;
    int curMon = curWs / WORKSPACES_PER_MON;
    if (curMon >= static_cast<int>(g_monitors.size())) return;

    if (g_gameWindows.find(fg) != g_gameWindows.end() || IsGameWindow(fg)) return;
    if (g_monocle[curWs]) return;

    POINT fgCenter = {};
    if (!GetWindowCenter(fg, fgCenter)) return;

    // 1. Try spatial swap within current workspace
    HWND bestInWs = nullptr;
    double bestScore = 1e18;
    for (HWND cand : g_workspaces[curWs]) {
        if (cand == fg || !IsWindow(cand) || !IsWindowVisible(cand) || IsIconic(cand) || IsWindowCloaked(cand)) continue;
        if (g_gameWindows.find(cand) != g_gameWindows.end() || IsGameWindow(cand)) continue;

        POINT candCenter = {};
        if (!GetWindowCenter(cand, candCenter)) continue;
        double score = 0.0;
        if (ScoreDirectionalCandidate(fgCenter, candCenter, dir, score)) {
            if (score < bestScore) {
                bestScore = score;
                bestInWs = cand;
            }
        }
    }

    if (bestInWs) {
        auto itA = std::find(g_workspaces[curWs].begin(), g_workspaces[curWs].end(), fg);
        auto itB = std::find(g_workspaces[curWs].begin(), g_workspaces[curWs].end(), bestInWs);
        if (itA != g_workspaces[curWs].end() && itB != g_workspaces[curWs].end()) {
            std::iter_swap(itA, itB);
            TileWorkspace(curWs);
            FocusWindow(fg);
        }
        return;
    }

    // 2. At edge: teleport across monitor boundary to adjacent monitor's active workspace
    RECT curWa = g_monitors[curMon].workArea;
    POINT curMonCenter = { (curWa.left + curWa.right) / 2, (curWa.top + curWa.bottom) / 2 };

    int bestMon = -1;
    double bestMonScore = 1e18;
    for (size_t m = 0; m < g_monitors.size(); ++m) {
        if (static_cast<int>(m) == curMon) continue;
        RECT wa = g_monitors[m].workArea;
        POINT monCenter = { (wa.left + wa.right) / 2, (wa.top + wa.bottom) / 2 };
        double score = 0.0;
        if (ScoreDirectionalCandidate(curMonCenter, monCenter, dir, score)) {
            if (score < bestMonScore) {
                bestMonScore = score;
                bestMon = static_cast<int>(m);
            }
        }
    }

    if (bestMon != -1) {
        int targetWs = g_monitors[bestMon].activeWorkspace;
        if (HasGameWindow(targetWs)) {
            int sib = FindAvailableSiblingWorkspace(bestMon, targetWs, true);
            if (sib != -1) targetWs = sib;
        }
        if (g_monocle[targetWs]) {
            ExitMonocle(targetWs, false);
        }
        RemoveFromAllWorkspaces(fg);
        // Insert on the entry edge of the destination monitor:
        // Moving Right/Down enters from the Left/Top edge -> slot 0;
        // Moving Left/Up enters from the Right/Bottom edge -> back slot.
        if (dir == Dir::Right || dir == Dir::Down) {
            g_workspaces[targetWs].insert(g_workspaces[targetWs].begin(), fg);
        } else {
            g_workspaces[targetWs].push_back(fg);
        }
        TileWorkspace(curWs);
        if (g_monitors[bestMon].activeWorkspace == targetWs) {
            TileWorkspace(targetWs);
            FocusWindow(fg);
        } else {
            HideWindowInternal(fg);
        }
        UpdateOverlay();
    }
}

void CloseActiveWindow() {
    HWND fg = GetActiveTargetWindow();
    if (!fg || !IsWindow(fg)) return;
    if (fg == g_hwndMain || fg == g_hwndOverlay || IsShellClass(fg)) return;
    if (FindWindowWorkspace(fg) != -1 || IsManageableWindow(fg)) {
        PostMessageW(fg, WM_CLOSE, 0, 0);
    }
}

// ---------------------------------------------------------------------------
// Startup Enumeration & Event Hooks (Tasks 2, 3, 5, 6)
// ---------------------------------------------------------------------------

BOOL CALLBACK InitialEnumProc(HWND hwnd, LPARAM) {
    AssignNewWindow(hwnd, false);
    return TRUE;
}

void CALLBACK WinEventProc(HWINEVENTHOOK, DWORD event, HWND hwnd, LONG idObject, LONG idChild, DWORD, DWORD) {
    if (idObject != OBJID_WINDOW || idChild != CHILDID_SELF || !hwnd) return;

    if (event == EVENT_SYSTEM_FOREGROUND) {
        UpdateOverlayVisibility();
        return;
    }

    if (event == EVENT_OBJECT_SHOW) {
        if (g_suppressWinEventShow) return;
        g_hiddenByUs.erase(hwnd);
        if (FindWindowWorkspace(hwnd) == -1) {
            AssignNewWindow(hwnd, true);
        }
        return;
    }

    if (event == EVENT_OBJECT_HIDE) {
        if (g_hiddenByUs.find(hwnd) != g_hiddenByUs.end()) return;
        if (IsWindowVisible(hwnd)) return;
        int ws = FindWindowWorkspace(hwnd);
        if (ws == -1) return;
        int monIdx = ws / WORKSPACES_PER_MON;
        if (monIdx >= static_cast<int>(g_monitors.size())) return;
        if (g_monitors[monIdx].activeWorkspace != ws || g_monocle[ws]) return;
        RemoveFromAllWorkspaces(hwnd);
        g_gameWindows.erase(hwnd);
        TileWorkspace(ws);
        UpdateOverlay();
        return;
    }

    if (event == EVENT_OBJECT_CLOAKED) {
        int ws = FindWindowWorkspace(hwnd);
        if (ws == -1) return;
        int monIdx = ws / WORKSPACES_PER_MON;
        if (monIdx < static_cast<int>(g_monitors.size()) && g_monitors[monIdx].activeWorkspace == ws) {
            TileWorkspace(ws);
        }
        UpdateOverlay();
        return;
    }

    if (event == EVENT_OBJECT_UNCLOAKED) {
        int ws = FindWindowWorkspace(hwnd);
        if (ws == -1) {
            AssignNewWindow(hwnd, true);
            return;
        }
        int monIdx = ws / WORKSPACES_PER_MON;
        if (monIdx < static_cast<int>(g_monitors.size()) && g_monitors[monIdx].activeWorkspace == ws) {
            TileWorkspace(ws);
        }
        UpdateOverlay();
        return;
    }

    if (event == EVENT_OBJECT_DESTROY) {
        g_hiddenByUs.erase(hwnd);
        int ws = FindWindowWorkspace(hwnd);
        if (ws == -1) return;
        if (g_monocle[ws] && g_monocleHwnd[ws] == hwnd) {
            ExitMonocle(ws, false);
        }
        RemoveFromAllWorkspaces(hwnd);
        g_gameWindows.erase(hwnd);
        int monIdx = ws / WORKSPACES_PER_MON;
        if (monIdx < static_cast<int>(g_monitors.size()) && g_monitors[monIdx].activeWorkspace == ws) {
            TileWorkspace(ws);
        }
        UpdateOverlay();
        return;
    }

    if (event == EVENT_SYSTEM_MINIMIZESTART) {
        int ws = FindWindowWorkspace(hwnd);
        if (ws == -1) return;
        if (g_monocle[ws] && g_monocleHwnd[ws] == hwnd) {
            ExitMonocle(ws, false);
        }
        int monIdx = ws / WORKSPACES_PER_MON;
        if (monIdx < static_cast<int>(g_monitors.size()) && g_monitors[monIdx].activeWorkspace == ws) {
            TileWorkspace(ws);
        }
        UpdateOverlay();
        return;
    }

    if (event == EVENT_SYSTEM_MINIMIZEEND) {
        int ws = FindWindowWorkspace(hwnd);
        if (ws == -1) return;
        int monIdx = ws / WORKSPACES_PER_MON;
        if (monIdx < static_cast<int>(g_monitors.size()) && g_monitors[monIdx].activeWorkspace == ws) {
            TileWorkspace(ws);
        }
        UpdateOverlay();
    }
}

// ---------------------------------------------------------------------------
// Low-Level Keyboard Hook (Tasks 1, 4, 6 — Strictly Non-Blocking)
// ---------------------------------------------------------------------------

void SendDummyKeyToSuppressStartMenu() {
    INPUT inputs[2] = {};
    inputs[0].type = INPUT_KEYBOARD;
    inputs[0].ki.wVk = 0xFF;
    inputs[1].type = INPUT_KEYBOARD;
    inputs[1].ki.wVk = 0xFF;
    inputs[1].ki.dwFlags = KEYEVENTF_KEYUP;
    SendInput(2, inputs, sizeof(INPUT));
}

LRESULT CALLBACK LowLevelKeyboardProc(int nCode, WPARAM wParam, LPARAM lParam) {
    if (nCode == HC_ACTION) {
        auto* kb = reinterpret_cast<KBDLLHOOKSTRUCT*>(lParam);
        if ((kb->flags & LLKHF_INJECTED) || kb->vkCode == 0xFF) {
            return CallNextHookEx(g_kbHook, nCode, wParam, lParam);
        }

        if (wParam == WM_KEYUP || wParam == WM_SYSKEYUP) {
            if ((kb->vkCode == VK_LWIN || kb->vkCode == VK_RWIN) && g_suppressStartMenu) {
                g_suppressStartMenu = false;
                SendDummyKeyToSuppressStartMenu();
            }
            if (kb->vkCode < 256 && g_swallowedKeys[kb->vkCode]) {
                g_swallowedKeys[kb->vkCode] = false;
                return 1;
            }
            return CallNextHookEx(g_kbHook, nCode, wParam, lParam);
        }

        if (wParam == WM_KEYDOWN || wParam == WM_SYSKEYDOWN) {
            bool winDown = IsKeyDown(VK_LWIN) || IsKeyDown(VK_RWIN);
            bool shiftDown = IsKeyDown(VK_SHIFT);
            bool ctrlDown = IsKeyDown(VK_CONTROL);
            bool altDown = IsKeyDown(VK_MENU);

            if (winDown && !ctrlDown && !altDown) {
                if (kb->vkCode >= '1' && kb->vkCode <= '9') {
                    if (!g_swallowedKeys[kb->vkCode]) {
                        int wsIdx = static_cast<int>(kb->vkCode - '1');
                        PostMessageW(g_hwndMain, shiftDown ? WM_APP_MOVE_TO_WS : WM_APP_SWITCH_WS, wsIdx, 0);
                        g_swallowedKeys[kb->vkCode] = true;
                    }
                    g_suppressStartMenu = true;
                    return 1;
                }

                if (shiftDown && kb->vkCode == 'Q') {
                    if (!g_swallowedKeys[kb->vkCode]) {
                        PostMessageW(g_hwndMain, WM_APP_CLOSE_ACTIVE, 0, 0);
                        g_swallowedKeys[kb->vkCode] = true;
                    }
                    g_suppressStartMenu = true;
                    return 1;
                }

                if (!shiftDown && kb->vkCode == 'F') {
                    if (!g_swallowedKeys['F']) {
                        HWND fg = GetActiveTargetWindow();
                        if (fg && FindWindowWorkspace(fg) != -1 &&
                            g_gameWindows.find(fg) == g_gameWindows.end() &&
                            !IsGameWindow(fg)) {
                            PostMessageW(g_hwndMain, WM_APP_TOGGLE_MONOCLE, reinterpret_cast<WPARAM>(fg), 0);
                        }
                        g_swallowedKeys['F'] = true;
                    }
                    g_suppressStartMenu = true;
                    return 1;
                }

                int dir = -1;
                switch (kb->vkCode) {
                case 'H': case VK_LEFT:  dir = static_cast<int>(Dir::Left); break;
                case 'J': case VK_DOWN:  dir = static_cast<int>(Dir::Down); break;
                case 'K': case VK_UP:    dir = static_cast<int>(Dir::Up); break;
                case 'L': case VK_RIGHT: dir = static_cast<int>(Dir::Right); break;
                default: break;
                }
                if (dir != -1) {
                    PostMessageW(g_hwndMain, shiftDown ? WM_APP_MOVE_DIR : WM_APP_FOCUS_DIR, dir, 0);
                    g_suppressStartMenu = true;
                    if (kb->vkCode < 256) g_swallowedKeys[kb->vkCode] = true;
                    return 1;
                }
            }
        }
    }
    return CallNextHookEx(g_kbHook, nCode, wParam, lParam);
}

// ---------------------------------------------------------------------------
// Taskbar Workspace Indicator Overlay (Task 7 — Double-Buffered GDI+)
// ---------------------------------------------------------------------------

int ScaleDpi(int px, UINT dpi) {
    return MulDiv(px, static_cast<int>(dpi), 96);
}

void AddRoundRect(Gdiplus::GraphicsPath& path, Gdiplus::REAL x, Gdiplus::REAL y,
                  Gdiplus::REAL w, Gdiplus::REAL h, Gdiplus::REAL r) {
    if (r <= 0.0f) {
        path.AddRectangle(Gdiplus::RectF(x, y, w, h));
        return;
    }
    Gdiplus::REAL d = r * 2.0f;
    path.AddArc(x, y, d, d, 180.0f, 90.0f);
    path.AddArc(x + w - d, y, d, d, 270.0f, 90.0f);
    path.AddArc(x + w - d, y + h - d, d, d, 0.0f, 90.0f);
    path.AddArc(x, y + h - d, d, d, 90.0f, 90.0f);
    path.CloseFigure();
}

bool ShouldHideOverlayForFullscreen(HWND hTaskbar) {
    if (!hTaskbar || !IsWindowVisible(hTaskbar)) return true;

    HMONITOR tbMon = MonitorFromWindow(hTaskbar, MONITOR_DEFAULTTONEAREST);
    for (size_t i = 0; i < g_monitors.size(); ++i) {
        if (g_monitors[i].hMon == tbMon && g_monocle[g_monitors[i].activeWorkspace]) {
            return true;
        }
    }

    HWND fg = GetActiveTargetWindow();
    if (fg && fg != hTaskbar && fg != g_hwndOverlay && !IsShellClass(fg)) {
        HMONITOR fgMon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if (fgMon == tbMon) {
            LONG style = GetWindowLongW(fg, GWL_STYLE);
            bool isBorderlessOrGame = !(style & WS_CAPTION) ||
                                      (g_gameWindows.find(fg) != g_gameWindows.end()) ||
                                      IsGameWindow(fg);
            if (isBorderlessOrGame) {
                MONITORINFO mi = { sizeof(mi) };
                RECT fgRect = {};
                if (GetMonitorInfoW(tbMon, &mi) && GetWindowRect(fg, &fgRect)) {
                    if (fgRect.left <= mi.rcMonitor.left && fgRect.top <= mi.rcMonitor.top &&
                        fgRect.right >= mi.rcMonitor.right && fgRect.bottom >= mi.rcMonitor.bottom) {
                        return true;
                    }
                }
            }
        }
    }
    return false;
}

void UpdateOverlayVisibility() {
    if (!g_hwndOverlay || !IsWindow(g_hwndOverlay)) return;
    HWND hTaskbar = FindWindowW(L"Shell_TrayWnd", nullptr);
    if (ShouldHideOverlayForFullscreen(hTaskbar)) {
        if (IsWindowVisible(g_hwndOverlay)) {
            ShowWindow(g_hwndOverlay, SW_HIDE);
        }
    } else {
        UpdateOverlay();
    }
}

void UpdateOverlay() {
    if (!g_hwndOverlay || !IsWindow(g_hwndOverlay)) return;

    HWND hTaskbar = FindWindowW(L"Shell_TrayWnd", nullptr);
    if (ShouldHideOverlayForFullscreen(hTaskbar)) {
        if (IsWindowVisible(g_hwndOverlay)) {
            ShowWindow(g_hwndOverlay, SW_HIDE);
        }
        return;
    }

    RECT tbRect = {};
    if (!GetWindowRect(hTaskbar, &tbRect)) return;

    UINT dpi = GetDpiForWindow(hTaskbar);
    if (dpi == 0) dpi = 96;

    int padX = ScaleDpi(7, dpi);
    int padY = ScaleDpi(5, dpi);
    int pillW = ScaleDpi(22, dpi);
    int pillH = ScaleDpi(24, dpi);
    int pillGap = ScaleDpi(3, dpi);
    int groupGap = ScaleDpi(10, dpi);
    int sepPad = ScaleDpi(4, dpi);

    int totalW = padX * 2 + TOTAL_WORKSPACES * pillW + 6 * pillGap + 2 * groupGap;
    int totalH = padY * 2 + pillH;

    // Anchor left of the system tray clock (TrayNotifyWnd) on Shell_TrayWnd
    int x = tbRect.right - totalW - ScaleDpi(220, dpi);
    HWND hTrayNotify = FindWindowExW(hTaskbar, nullptr, L"TrayNotifyWnd", nullptr);
    if (hTrayNotify) {
        RECT tnRect = {};
        if (GetWindowRect(hTrayNotify, &tnRect) && tnRect.left > tbRect.left + totalW) {
            x = tnRect.left - totalW - ScaleDpi(8, dpi);
        }
    }
    if (x < tbRect.left + ScaleDpi(4, dpi)) {
        x = tbRect.left + ScaleDpi(4, dpi);
    }
    int y = tbRect.top + ((tbRect.bottom - tbRect.top) - totalH) / 2;

    // Create 32-bit premultiplied ARGB DIB for flicker-free layered rendering
    HDC hdcScreen = GetDC(nullptr);
    HDC hdcMem = CreateCompatibleDC(hdcScreen);
    BITMAPINFO bmi = {};
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = totalW;
    bmi.bmiHeader.biHeight = -totalH; // Top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    void* bits = nullptr;
    HBITMAP hBmp = CreateDIBSection(hdcMem, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0);
    if (hBmp) {
        HGDIOBJ oldBmp = SelectObject(hdcMem, hBmp);

        {
            Gdiplus::Graphics g(hdcMem);
            g.SetSmoothingMode(Gdiplus::SmoothingModeAntiAlias);
            g.SetTextRenderingHint(Gdiplus::TextRenderingHintAntiAliasGridFit);
            g.Clear(Gdiplus::Color(0, 0, 0, 0));

            // Container background
            Gdiplus::GraphicsPath bgPath;
            AddRoundRect(bgPath, 0.5f, 0.5f,
                         static_cast<Gdiplus::REAL>(totalW - 1),
                         static_cast<Gdiplus::REAL>(totalH - 1),
                         static_cast<Gdiplus::REAL>(ScaleDpi(8, dpi)));
            Gdiplus::SolidBrush bgBrush(Gdiplus::Color(225, 24, 24, 28));
            Gdiplus::Pen bgPen(Gdiplus::Color(55, 255, 255, 255), 1.0f);
            g.FillPath(&bgBrush, &bgPath);
            g.DrawPath(&bgPen, &bgPath);

            Gdiplus::FontFamily fontFamily(L"Segoe UI");
            Gdiplus::REAL fontSize = static_cast<Gdiplus::REAL>(ScaleDpi(11, dpi));
            Gdiplus::Font fontBold(&fontFamily, fontSize, Gdiplus::FontStyleBold, Gdiplus::UnitPixel);
            Gdiplus::Font fontReg(&fontFamily, fontSize, Gdiplus::FontStyleRegular, Gdiplus::UnitPixel);

            Gdiplus::StringFormat sf;
            sf.SetAlignment(Gdiplus::StringAlignmentCenter);
            sf.SetLineAlignment(Gdiplus::StringAlignmentCenter);

            Gdiplus::Pen sepPen(Gdiplus::Color(50, 255, 255, 255), 1.0f);

            int curX = padX;
            for (int i = 0; i < TOTAL_WORKSPACES; ++i) {
                if (i > 0 && (i % WORKSPACES_PER_MON) == 0) {
                    int sepX = curX + (groupGap - pillGap) / 2;
                    g.DrawLine(&sepPen,
                               static_cast<Gdiplus::REAL>(sepX), static_cast<Gdiplus::REAL>(padY + sepPad),
                               static_cast<Gdiplus::REAL>(sepX), static_cast<Gdiplus::REAL>(totalH - padY - sepPad));
                    curX += groupGap - pillGap;
                }

                RECT pr = { curX, padY, curX + pillW, padY + pillH };
                g_pillRects[i] = pr;

                int mon = i / WORKSPACES_PER_MON;
                bool monExists = mon < static_cast<int>(g_monitors.size());
                bool isActive = monExists && (g_monitors[mon].activeWorkspace == i);
                bool isOccupied = !g_workspaces[i].empty();
                bool isMonocle = g_monocle[i];
                bool isHovered = (g_hoveredPill == i);

                Gdiplus::GraphicsPath pillPath;
                AddRoundRect(pillPath,
                             static_cast<Gdiplus::REAL>(pr.left),
                             static_cast<Gdiplus::REAL>(pr.top),
                             static_cast<Gdiplus::REAL>(pillW),
                             static_cast<Gdiplus::REAL>(pillH),
                             static_cast<Gdiplus::REAL>(ScaleDpi(5, dpi)));

                Gdiplus::Color fillCol;
                Gdiplus::Color borderCol(0, 0, 0, 0);
                Gdiplus::Color textCol;

                if (isActive) {
                    fillCol = isHovered ? Gdiplus::Color(255, 26, 138, 228) : Gdiplus::Color(255, 0, 120, 212);
                    textCol = Gdiplus::Color(255, 255, 255, 255);
                } else if (isOccupied) {
                    fillCol = isHovered ? Gdiplus::Color(210, 66, 68, 78) : Gdiplus::Color(180, 48, 50, 58);
                    borderCol = Gdiplus::Color(100, 255, 255, 255);
                    textCol = Gdiplus::Color(255, 238, 240, 245);
                } else {
                    fillCol = isHovered ? Gdiplus::Color(160, 52, 54, 62) : Gdiplus::Color(70, 38, 40, 46);
                    textCol = monExists ? Gdiplus::Color(170, 175, 180, 190) : Gdiplus::Color(85, 130, 135, 145);
                }

                Gdiplus::SolidBrush pBrush(fillCol);
                g.FillPath(&pBrush, &pillPath);
                if (borderCol.GetAlpha() > 0) {
                    Gdiplus::Pen pPen(borderCol, 1.0f);
                    g.DrawPath(&pPen, &pillPath);
                }

                wchar_t label[2] = { static_cast<wchar_t>(L'1' + i), L'\0' };
                Gdiplus::SolidBrush tBrush(textCol);
                Gdiplus::RectF textRect(
                    static_cast<Gdiplus::REAL>(pr.left),
                    static_cast<Gdiplus::REAL>(pr.top - ScaleDpi(1, dpi)),
                    static_cast<Gdiplus::REAL>(pillW),
                    static_cast<Gdiplus::REAL>(pillH));
                g.DrawString(label, 1, isActive ? &fontBold : &fontReg, textRect, &sf, &tBrush);

                // Occupied dot indicator on inactive workspaces
                if (!isActive && isOccupied) {
                    Gdiplus::REAL dotSize = static_cast<Gdiplus::REAL>(ScaleDpi(3, dpi));
                    Gdiplus::SolidBrush dotBrush(Gdiplus::Color(230, 120, 195, 255));
                    g.FillEllipse(&dotBrush,
                                  static_cast<Gdiplus::REAL>(pr.left) + (pillW - dotSize) * 0.5f,
                                  static_cast<Gdiplus::REAL>(pr.bottom) - dotSize - ScaleDpi(2, dpi),
                                  dotSize, dotSize);
                }

                // Monocle active badge (top-right amber dot)
                if (isMonocle) {
                    Gdiplus::REAL badgeSize = static_cast<Gdiplus::REAL>(ScaleDpi(5, dpi));
                    Gdiplus::SolidBrush badgeBrush(Gdiplus::Color(255, 250, 204, 21));
                    g.FillEllipse(&badgeBrush,
                                  static_cast<Gdiplus::REAL>(pr.right) - badgeSize - ScaleDpi(2, dpi),
                                  static_cast<Gdiplus::REAL>(pr.top) + ScaleDpi(2, dpi),
                                  badgeSize, badgeSize);
                }

                curX += pillW + pillGap;
            }
        }

        POINT ptDst = { x, y };
        POINT ptSrc = { 0, 0 };
        SIZE sizeWnd = { totalW, totalH };
        BLENDFUNCTION blend = {};
        blend.BlendOp = AC_SRC_OVER;
        blend.SourceConstantAlpha = 255;
        blend.AlphaFormat = AC_SRC_ALPHA;

        UpdateLayeredWindow(g_hwndOverlay, hdcScreen, &ptDst, &sizeWnd, hdcMem, &ptSrc, 0, &blend, ULW_ALPHA);

        bool rectChanged = (g_lastOverlayRect.left != x || g_lastOverlayRect.top != y ||
                            g_lastOverlayRect.right != totalW || g_lastOverlayRect.bottom != totalH);
        g_lastOverlayRect = { x, y, totalW, totalH };

        if (!IsWindowVisible(g_hwndOverlay) || rectChanged) {
            SetWindowPos(g_hwndOverlay, HWND_TOPMOST, x, y, totalW, totalH,
                         SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        // Ensure overlay stays above Shell_TrayWnd even after taskbar clicks
        SetWindowPos(g_hwndOverlay, HWND_TOP, 0, 0, 0, 0,
                     SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);

        SelectObject(hdcMem, oldBmp);
        DeleteObject(hBmp);
    }

    DeleteDC(hdcMem);
    ReleaseDC(nullptr, hdcScreen);
}

int HitTestPill(POINT pt) {
    for (int i = 0; i < TOTAL_WORKSPACES; ++i) {
        if (PtInRect(&g_pillRects[i], pt)) {
            return i;
        }
    }
    return -1;
}

LRESULT CALLBACK OverlayWndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    switch (msg) {
    case WM_MOUSEACTIVATE:
        return MA_NOACTIVATE;

    case WM_MOUSEMOVE: {
        POINT pt = { static_cast<short>(LOWORD(lParam)), static_cast<short>(HIWORD(lParam)) };
        if (!g_trackingMouse) {
            TRACKMOUSEEVENT tme = { sizeof(tme), TME_LEAVE, hwnd, 0 };
            TrackMouseEvent(&tme);
            g_trackingMouse = true;
        }
        int hit = HitTestPill(pt);
        if (hit != g_hoveredPill) {
            g_hoveredPill = hit;
            UpdateOverlay();
        }
        return 0;
    }

    case WM_MOUSELEAVE:
        g_trackingMouse = false;
        if (g_hoveredPill != -1) {
            g_hoveredPill = -1;
            UpdateOverlay();
        }
        return 0;

    case WM_LBUTTONDOWN: {
        POINT pt = { static_cast<short>(LOWORD(lParam)), static_cast<short>(HIWORD(lParam)) };
        int hit = HitTestPill(pt);
        if (hit != -1) {
            SwitchWorkspace(hit);
        }
        return 0;
    }

    default:
        return DefWindowProcW(hwnd, msg, wParam, lParam);
    }
}

// ---------------------------------------------------------------------------
// Tray Icon & Main Window Procedure (Task 4)
// ---------------------------------------------------------------------------

HICON CreateProgrammaticTrayIcon() {
    constexpr int sz = 16;
    HDC hdcScreen = GetDC(nullptr);
    HDC hdcMem = CreateCompatibleDC(hdcScreen);

    BITMAPINFO bmi = {};
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = sz;
    bmi.bmiHeader.biHeight = -sz;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    void* bits = nullptr;
    HBITMAP hColor = CreateDIBSection(hdcMem, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0);
    HBITMAP hMask = CreateBitmap(sz, sz, 1, 1, nullptr);

    if (hColor && hMask) {
        HGDIOBJ oldBmp = SelectObject(hdcMem, hColor);
        {
            Gdiplus::Graphics g(hdcMem);
            g.SetSmoothingMode(Gdiplus::SmoothingModeAntiAlias);
            g.Clear(Gdiplus::Color(0, 0, 0, 0));

            Gdiplus::SolidBrush blueBrush(Gdiplus::Color(255, 0, 120, 212));
            Gdiplus::SolidBrush lightBrush(Gdiplus::Color(255, 235, 242, 250));

            // 1 + 2 master-stack tiling glyph
            g.FillRectangle(&blueBrush, 1, 1, 6, 14);
            g.FillRectangle(&lightBrush, 9, 1, 6, 6);
            g.FillRectangle(&lightBrush, 9, 9, 6, 6);
        }
        SelectObject(hdcMem, oldBmp);

        ICONINFO ii = {};
        ii.fIcon = TRUE;
        ii.hbmColor = hColor;
        ii.hbmMask = hMask;
        HICON hIcon = CreateIconIndirect(&ii);

        DeleteObject(hColor);
        DeleteObject(hMask);
        DeleteDC(hdcMem);
        ReleaseDC(nullptr, hdcScreen);
        if (hIcon) return hIcon;
    } else {
        if (hColor) DeleteObject(hColor);
        if (hMask) DeleteObject(hMask);
        DeleteDC(hdcMem);
        ReleaseDC(nullptr, hdcScreen);
    }
    return LoadIconW(nullptr, IDI_APPLICATION);
}

void AddTrayIcon() {
    if (!g_hwndMain) return;
    g_nid = {};
    g_nid.cbSize = sizeof(g_nid);
    g_nid.hWnd = g_hwndMain;
    g_nid.uID = 1;
    g_nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    g_nid.uCallbackMessage = WM_TRAYICON;
    g_nid.hIcon = g_trayIcon ? g_trayIcon : LoadIconW(nullptr, IDI_APPLICATION);
    wcscpy_s(g_nid.szTip, L"WM - Tiling Workspace Manager");
    Shell_NotifyIconW(NIM_ADD, &g_nid);
}

void RemoveTrayIcon() {
    if (g_nid.hWnd) {
        Shell_NotifyIconW(NIM_DELETE, &g_nid);
        g_nid.hWnd = nullptr;
    }
}

void ShowTrayMenu() {
    POINT pt = {};
    GetCursorPos(&pt);

    HMENU hMenu = CreatePopupMenu();
    if (!hMenu) return;

    AppendMenuW(hMenu, MF_STRING, IDM_RELOAD_RULES, L"Reload Rules (rules.ini)");
    AppendMenuW(hMenu, MF_SEPARATOR, 0, nullptr);
    AppendMenuW(hMenu, MF_STRING, IDM_EXIT, L"Exit (Restore All Windows)");

    SetForegroundWindow(g_hwndMain);
    TrackPopupMenu(hMenu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
                   pt.x, pt.y, 0, g_hwndMain, nullptr);
    PostMessageW(g_hwndMain, WM_NULL, 0, 0);
    DestroyMenu(hMenu);
}

LRESULT CALLBACK MainWndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    if (g_wmTaskbarCreated != 0 && msg == g_wmTaskbarCreated) {
        AddTrayIcon();
        UpdateOverlay();
        return 0;
    }

    switch (msg) {
    case WM_APP_SWITCH_WS:
        SwitchWorkspace(static_cast<int>(wParam));
        return 0;

    case WM_APP_MOVE_TO_WS:
        MoveWindowToWorkspace(static_cast<int>(wParam));
        return 0;

    case WM_APP_FOCUS_DIR:
        FocusDirection(static_cast<Dir>(wParam));
        return 0;

    case WM_APP_MOVE_DIR:
        MoveDirection(static_cast<Dir>(wParam));
        return 0;

    case WM_APP_CLOSE_ACTIVE:
        CloseActiveWindow();
        return 0;

    case WM_APP_TOGGLE_MONOCLE:
        ToggleMonocle(reinterpret_cast<HWND>(wParam));
        return 0;

#ifdef WM_TEST_HARNESS
    case WM_APP_TEST_SET_FG:
        g_testFgHwnd = reinterpret_cast<HWND>(wParam);
        UpdateOverlayVisibility();
        return 0;
    case WM_APP_TEST_GET_FG:
        return reinterpret_cast<LRESULT>(g_testFgHwnd);
    case WM_APP_TEST_GET_ACTIVE_WS: {
        int m = static_cast<int>(wParam);
        if (m < 0 || m >= static_cast<int>(g_monitors.size())) return -1;
        return g_monitors[m].activeWorkspace;
    }
    case WM_APP_TEST_GET_WS_COUNT: {
        int w = static_cast<int>(wParam);
        if (w < 0 || w >= TOTAL_WORKSPACES) return -1;
        CleanDeadHandles(w);
        return static_cast<LRESULT>(g_workspaces[w].size());
    }
    case WM_APP_TEST_IS_MONOCLE: {
        int w = static_cast<int>(wParam);
        if (w < 0 || w >= TOTAL_WORKSPACES) return 0;
        return g_monocle[w] ? 1 : 0;
    }
    case WM_APP_TEST_IS_GAME:
        return (g_gameWindows.find(reinterpret_cast<HWND>(wParam)) != g_gameWindows.end()) ? 1 : 0;
    case WM_APP_TEST_GET_OVERLAY_HWND:
        return reinterpret_cast<LRESULT>(g_hwndOverlay);
    case WM_APP_TEST_CLICK_PILL: {
        int w = static_cast<int>(wParam);
        if (w < 0 || w >= TOTAL_WORKSPACES || !g_hwndOverlay) return 0;
        int cx = (g_pillRects[w].left + g_pillRects[w].right) / 2;
        int cy = (g_pillRects[w].top + g_pillRects[w].bottom) / 2;
        SendMessageW(g_hwndOverlay, WM_LBUTTONDOWN, MK_LBUTTON, MAKELPARAM(cx, cy));
        return 1;
    }
    case WM_APP_TEST_GET_MON_COUNT:
        return static_cast<LRESULT>(g_monitors.size());
    case WM_APP_TEST_GET_WS_AT: {
        int w = static_cast<int>(wParam);
        size_t idx = static_cast<size_t>(lParam);
        if (w < 0 || w >= TOTAL_WORKSPACES || idx >= g_workspaces[w].size()) return 0;
        return reinterpret_cast<LRESULT>(g_workspaces[w][idx]);
    }
#endif

    case WM_TRAYICON:
        if (LOWORD(lParam) == WM_RBUTTONUP || LOWORD(lParam) == WM_CONTEXTMENU) {
            ShowTrayMenu();
        }
        return 0;

    case WM_COMMAND:
        switch (LOWORD(wParam)) {
        case IDM_RELOAD_RULES:
            LoadRules();
            return 0;
        case IDM_EXIT:
            RestoreAllWindows();
            RemoveTrayIcon();
            PostQuitMessage(0);
            return 0;
        default:
            break;
        }
        break;

    case WM_TIMER:
        if (wParam == TIMER_OVERLAY_SYNC) {
            UpdateOverlayVisibility();
        }
        return 0;

    case WM_DISPLAYCHANGE:
        InitMonitors(true);
        for (size_t i = 0; i < g_monitors.size(); ++i) {
            TileWorkspace(g_monitors[i].activeWorkspace);
        }
        UpdateOverlay();
        return 0;

    case WM_QUERYENDSESSION:
        RestoreAllWindows();
        return TRUE;

    case WM_ENDSESSION:
        if (wParam) {
            RestoreAllWindows();
        }
        return 0;

    case WM_DESTROY:
        RestoreAllWindows();
        RemoveTrayIcon();
        PostQuitMessage(0);
        return 0;

    default:
        break;
    }

    return DefWindowProcW(hwnd, msg, wParam, lParam);
}

#ifndef WM_UNIT_TEST
} // namespace

// ---------------------------------------------------------------------------
// Entry Point (/SUBSYSTEM:WINDOWS)
// ---------------------------------------------------------------------------

int WINAPI WinMain(HINSTANCE hInstance, HINSTANCE, LPSTR, int) {
#ifdef WM_TEST_HARNESS
    {
        int argc = 0;
        LPWSTR* argv = CommandLineToArgvW(GetCommandLineW(), &argc);
        if (argv) {
            for (int i = 1; i + 1 < argc; ++i) {
                if (wcscmp(argv[i], L"--only-pid") == 0) {
                    g_testOnlyPid = static_cast<DWORD>(_wtoi(argv[i + 1]));
                } else if (wcscmp(argv[i], L"--rules") == 0) {
                    g_testRulesPath = argv[i + 1];
                }
            }
            LocalFree(argv);
        }
    }
    HANDLE hMutex = CreateMutexW(nullptr, TRUE, L"Local\\WM_Test_Harness_Mutex");
#else
    HANDLE hMutex = CreateMutexW(nullptr, TRUE, L"Local\\WM_Native_Tiling_Daemon_Mutex");
#endif
    if (hMutex && GetLastError() == ERROR_ALREADY_EXISTS) {
        CloseHandle(hMutex);
        return 0;
    }

    g_hInstance = hInstance;
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    SetUnhandledExceptionFilter(UnhandledExceptionHandler);
    std::signal(SIGINT, SignalHandler);
    std::signal(SIGTERM, SignalHandler);
    std::atexit(RestoreAllWindows);

    Gdiplus::GdiplusStartupInput gdiplusStartupInput;
    if (Gdiplus::GdiplusStartup(&g_gdiplusToken, &gdiplusStartupInput, nullptr) != Gdiplus::Ok) {
        if (hMutex) CloseHandle(hMutex);
        return 1;
    }

    g_wmTaskbarCreated = RegisterWindowMessageW(L"TaskbarCreated");

    // Register main hidden window (top-level so it receives WM_QUERYENDSESSION & TaskbarCreated)
    WNDCLASSEXW mainWc = {};
    mainWc.cbSize = sizeof(mainWc);
    mainWc.lpfnWndProc = MainWndProc;
    mainWc.hInstance = hInstance;
#ifdef WM_TEST_HARNESS
    mainWc.lpszClassName = L"WM_TestMainHiddenWindow";
#else
    mainWc.lpszClassName = L"WM_MainHiddenWindow";
#endif
    RegisterClassExW(&mainWc);

    g_hwndMain = CreateWindowExW(
        0, mainWc.lpszClassName, L"WM Daemon",
        WS_OVERLAPPEDWINDOW, 0, 0, 0, 0,
        nullptr, nullptr, hInstance, nullptr);

    // Register Taskbar Workspace Indicator overlay window
    WNDCLASSEXW overlayWc = {};
    overlayWc.cbSize = sizeof(overlayWc);
    overlayWc.lpfnWndProc = OverlayWndProc;
    overlayWc.hInstance = hInstance;
    overlayWc.hCursor = LoadCursorW(nullptr, IDC_HAND);
#ifdef WM_TEST_HARNESS
    overlayWc.lpszClassName = L"WM_TestWorkspaceOverlay";
#else
    overlayWc.lpszClassName = L"WM_WorkspaceOverlay";
#endif
    RegisterClassExW(&overlayWc);

    g_hwndOverlay = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
        overlayWc.lpszClassName, L"",
        WS_POPUP, 0, 0, 260, 32,
        nullptr, nullptr, hInstance, nullptr);

#ifndef WM_TEST_HARNESS
    g_trayIcon = CreateProgrammaticTrayIcon();
    AddTrayIcon();
#endif

    LoadRules();
    InitMonitors(false);
    EnumWindows(InitialEnumProc, 0);

    for (size_t i = 0; i < g_monitors.size(); ++i) {
        TileWorkspace(g_monitors[i].activeWorkspace);
    }
    UpdateOverlay();

    // Install hooks
#ifndef WM_TEST_HARNESS
    g_kbHook = SetWindowsHookExW(WH_KEYBOARD_LL, LowLevelKeyboardProc, nullptr, 0);
#endif
    g_winEventObj = SetWinEventHook(
        EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, nullptr,
        WinEventProc, 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
    g_winEventCloak = SetWinEventHook(
        EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, nullptr,
        WinEventProc, 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
    g_winEventMin = SetWinEventHook(
        EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND, nullptr,
        WinEventProc, 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
    g_winEventFg = SetWinEventHook(
        EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, nullptr,
        WinEventProc, 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);

    SetTimer(g_hwndMain, TIMER_OVERLAY_SYNC, 750, nullptr);

    MSG msg = {};
    while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    KillTimer(g_hwndMain, TIMER_OVERLAY_SYNC);
    if (g_winEventFg) UnhookWinEvent(g_winEventFg);
    if (g_winEventMin) UnhookWinEvent(g_winEventMin);
    if (g_winEventCloak) UnhookWinEvent(g_winEventCloak);
    if (g_winEventObj) UnhookWinEvent(g_winEventObj);
    if (g_kbHook) UnhookWindowsHookEx(g_kbHook);

    RestoreAllWindows();
    RemoveTrayIcon();

    if (g_hwndOverlay && IsWindow(g_hwndOverlay)) DestroyWindow(g_hwndOverlay);
    if (g_hwndMain && IsWindow(g_hwndMain)) DestroyWindow(g_hwndMain);
    if (g_trayIcon) DestroyIcon(g_trayIcon);

    if (g_gdiplusToken) {
        Gdiplus::GdiplusShutdown(g_gdiplusToken);
    }

    if (hMutex) {
        ReleaseMutex(hMutex);
        CloseHandle(hMutex);
    }
    return 0;
}
#endif
