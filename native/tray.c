#define UNICODE
#define _UNICODE
#define COBJMACROS
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <commctrl.h>
#include <dwmapi.h>
#include <shellapi.h>
#include <shlobj.h>
#include <shobjidl.h>

#define EXIA_TRAY_MSG (WM_APP + 0x375)
#define EXIA_NOTIFY_MSG (WM_APP + 0x376)
#define EXIA_SHOW_MSG (WM_APP + 0x377)
#define EXIA_PLACE_MSG (WM_APP + 0x378)
#define EXIA_PANEL_GAP 12
#define EXIA_DARK_MODE 20
#define EXIA_CORNER 33
#define EXIA_CORNER_ROUND 2
#define EXIA_BACKDROP 38
#define EXIA_BACKDROP_ACRYLIC 3
#define EXIA_ACCENT_ACRYLIC 4
#define EXIA_TRAY_CLASS L"ExiaConnectTray"
static UINT taskbar_created;
static NOTIFYICONDATAW icon;
static BOOL busy, added, offer_update;

extern void connect_tray_request(int kind);
static HWND tray_window;
static LRESULT CALLBACK tray_proc(HWND w,UINT msg,WPARAM wp,LPARAM lp) {
    if (taskbar_created && msg == taskbar_created) {
        added=Shell_NotifyIconW(NIM_ADD,&icon);
        if (!added) connect_tray_request(1);
        return 0;
    } else if (msg == EXIA_NOTIFY_MSG) {
        NOTIFYICONDATAW *note = (NOTIFYICONDATAW *)lp;
        HWND front = GetForegroundWindow();
        DWORD owner = 0;
        if (front) GetWindowThreadProcessId(front, &owner);
        if (added && owner != GetCurrentProcessId()) {
            static HICON large;
            if (!large) LoadIconMetric(GetModuleHandleW(NULL), MAKEINTRESOURCEW(1), LIM_LARGE, &large);
            note->cbSize = sizeof(*note);
            note->hWnd = w;
            note->uID = icon.uID;
            note->uFlags = NIF_INFO;
            note->dwInfoFlags = NIIF_RESPECT_QUIET_TIME | (large ? NIIF_USER | NIIF_LARGE_ICON : NIIF_NONE);
            note->hBalloonIcon = large;
            Shell_NotifyIconW(NIM_MODIFY, note);
        }
        HeapFree(GetProcessHeap(), 0, note);
        return 0;
    } else if (msg == EXIA_SHOW_MSG) {
        connect_tray_request(1);
        return 0;
    } else if (msg == EXIA_TRAY_MSG) {
        if (lp == NIN_BALLOONUSERCLICK) {
            connect_tray_request(1);
            return 0;
        }
        if (lp == WM_LBUTTONUP || lp == NIN_SELECT || lp == NIN_KEYSELECT) {
            connect_tray_request(4);
        } else if (lp == WM_RBUTTONUP || lp == WM_CONTEXTMENU) {
            POINT p;
            GetCursorPos(&p);
            HMENU menu=CreatePopupMenu();
            if (!menu) return 0;
            if (offer_update && !busy) AppendMenuW(menu,MF_STRING,3,L"Update All");
            AppendMenuW(menu,MF_STRING,1,L"Open Exia Connect");
            AppendMenuW(menu,MF_STRING | (busy ? MF_GRAYED : 0),2,L"Quit Exia Connect");
            SetForegroundWindow(w);
            int cmd=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_RIGHTBUTTON,p.x,p.y,0,w,NULL);
            DestroyMenu(menu);
            PostMessageW(w,WM_NULL,0,0);
            if (cmd==1) connect_tray_request(1);
            if (cmd==2 && !busy) connect_tray_request(2);
            if (cmd==3 && !busy) connect_tray_request(3);
        }
        return 0;
    }
    return DefWindowProcW(w,msg,wp,lp);
}

int connect_tray_start(void) {
    // A never-shown top-level window: message-only windows miss TaskbarCreated.
    WNDCLASSW type = {0};
    type.lpfnWndProc = tray_proc;
    type.hInstance = GetModuleHandleW(NULL);
    type.lpszClassName = EXIA_TRAY_CLASS;
    if (!RegisterClassW(&type) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) return 0;
    tray_window = CreateWindowExW(WS_EX_TOOLWINDOW, type.lpszClassName, L"Exia Connect", WS_POPUP,
                                  0, 0, 0, 0, NULL, NULL, type.hInstance, NULL);
    if (!tray_window) return 0;
    taskbar_created=RegisterWindowMessageW(L"TaskbarCreated");
    icon.cbSize=sizeof(icon);
    icon.hWnd=tray_window;
    icon.uID=1;
    icon.uFlags=NIF_ICON|NIF_MESSAGE|NIF_TIP;
    icon.uCallbackMessage=EXIA_TRAY_MSG;
    icon.hIcon=LoadIconW(GetModuleHandleW(NULL),MAKEINTRESOURCEW(1));
    lstrcpynW(icon.szTip,L"Exia Connect",ARRAYSIZE(icon.szTip));
    added=icon.hIcon && Shell_NotifyIconW(NIM_ADD,&icon);
    if (!added) {
        DestroyWindow(tray_window);
        tray_window=NULL;
    }
    return added;
}
void connect_tray_stop(void) {
    if (added) Shell_NotifyIconW(NIM_DELETE,&icon);
    added=FALSE;
    if (tray_window) DestroyWindow(tray_window);
    tray_window=NULL;
}
void connect_tray_closed(void) {}
void connect_tray_busy(int value) {busy=value!=0;}
void connect_tray_update_all(int value) {offer_update=value!=0;}
void connect_window_front(void *handle) {
    HWND w=(HWND)handle;
    ShowWindow(w, IsIconic(w) ? SW_RESTORE : SW_SHOW);
    SetForegroundWindow(w);
}

static RECT panel_room(BOOL *left, BOOL *top) {
    POINT origin = {0, 0};
    MONITORINFO screen = {0};
    screen.cbSize = sizeof(screen);
    GetMonitorInfoW(MonitorFromPoint(origin, MONITOR_DEFAULTTOPRIMARY), &screen);
    RECT room = screen.rcWork;
    APPBARDATA bar = {0};
    bar.cbSize = sizeof(bar);
    if (SHAppBarMessage(ABM_GETTASKBARPOS, &bar)) {
        int wide = bar.rc.right - bar.rc.left, tall = bar.rc.bottom - bar.rc.top;
        *left = bar.uEdge == ABE_LEFT;
        *top = bar.uEdge == ABE_TOP;
        if (*left) room.left = max(room.left, screen.rcMonitor.left + wide);
        else if (*top) room.top = max(room.top, screen.rcMonitor.top + tall);
        else if (bar.uEdge == ABE_RIGHT) room.right = min(room.right, screen.rcMonitor.right - wide);
        else room.bottom = min(room.bottom, screen.rcMonitor.bottom - tall);
    }
    return room;
}
static HWND panel;
static double panel_width, panel_height;
static void panel_place(HWND w, BOOL first) {
    BOOL left = FALSE, top = FALSE;
    RECT room = panel_room(&left, &top);
    if (first) SetWindowPos(w, NULL, room.left, room.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    double scale = GetDpiForWindow(w) / 96.0;
    int gap = (int)(EXIA_PANEL_GAP * scale + 0.5);
    int width = (int)(panel_width * scale + 0.5), height = (int)(panel_height * scale + 0.5);
    if (w != panel) {
        int x = (room.left + room.right - width) / 2, y = (room.top + room.bottom - height) / 2;
        SetWindowPos(w, NULL, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE | (first ? 0 : SWP_NOMOVE));
        return;
    }
    height = min(height, room.bottom - room.top - 2 * gap);
    int x = left ? room.left + gap : room.right - gap - width;
    int y = top ? room.top + gap : room.bottom - gap - height;
    SetWindowPos(w, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
    if (first) connect_window_front(w);
}
static LRESULT CALLBACK panel_proc(HWND w, UINT msg, WPARAM wp, LPARAM lp, UINT_PTR id, DWORD_PTR data) {
    (void)data;
    if (msg == EXIA_PLACE_MSG) {
        panel_place(w, wp != 0);
        return 0;
    }
    if (msg == WM_NCACTIVATE) return DefWindowProcW(w, msg, TRUE, -1);
    if (msg == WM_NCDESTROY) {
        if (panel == w) panel = NULL;
        RemoveWindowSubclass(w, panel_proc, id);
    }
    return DefSubclassProc(w, msg, wp, lp);
}
typedef struct {
    int state, flags;
    DWORD color;
    int animation;
} AccentPolicy;
typedef struct {
    int attribute;
    void *data;
    SIZE_T size;
} CompositionData;
static void panel_accent(HWND w, int state, DWORD color) {
    BOOL (WINAPI *set)(HWND, CompositionData *) =
        (void *)GetProcAddress(GetModuleHandleW(L"user32.dll"), "SetWindowCompositionAttribute");
    AccentPolicy policy = {state, 0, color, 0};
    CompositionData data = {19, &policy, sizeof(policy)};
    if (set) set(w, &data);
}
void connect_panel_glass(void *handle, int hangs) {
    HWND w = (HWND)handle;
    if (hangs) panel = w;
    SetWindowSubclass(w, panel_proc, 1, 0);
    SetWindowLongPtrW(w, GWL_STYLE, (GetWindowLongPtrW(w, GWL_STYLE) & WS_VISIBLE) | WS_POPUP | WS_CLIPCHILDREN |
                                    (hangs ? 0 : WS_SYSMENU | WS_MINIMIZEBOX));
    BOOL dark = TRUE;
    DwmSetWindowAttribute(w, EXIA_DARK_MODE, &dark, sizeof(dark));
    int corner = EXIA_CORNER_ROUND;
    DwmSetWindowAttribute(w, EXIA_CORNER, &corner, sizeof(corner));
    int material = EXIA_BACKDROP_ACRYLIC;
    if (SUCCEEDED(DwmSetWindowAttribute(w, EXIA_BACKDROP, &material, sizeof(material)))) {
        MARGINS all = {-1, -1, -1, -1};
        panel_accent(w, 0, 0);
        DwmExtendFrameIntoClientArea(w, &all);
    } else {
        panel_accent(w, EXIA_ACCENT_ACRYLIC, 0x99202020);
    }
    SetWindowPos(w, NULL, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
}
void connect_panel_place(void *handle, double width, double height, int first) {
    panel_width = width;
    panel_height = height;
    PostMessageW((HWND)handle, EXIA_PLACE_MSG, first, 0);
}
void connect_hand_front(unsigned int pid) {
    AllowSetForegroundWindow(pid);
}
int connect_window_visible(void *handle) {
    HWND w=(HWND)handle;
    return IsWindowVisible(w) && !IsIconic(w);
}
// Return heap pages freed with the window and trim what Connect no longer touches.
void connect_release_memory(void) {
    HeapCompact(GetProcessHeap(), 0);
    SetProcessWorkingSetSize(GetCurrentProcess(), (SIZE_T)-1, (SIZE_T)-1);
}

// Use the per-user Start Menu. No elevated installer, registry hooks or scheduled tasks.
int connect_start_link(const wchar_t* exe) {
    PWSTR folder=NULL;
    IShellLinkW *link=NULL;
    IPersistFile *file=NULL;
    HRESULT init=CoInitializeEx(NULL,COINIT_APARTMENTTHREADED);
    if (FAILED(init) && init!=RPC_E_CHANGED_MODE) return 0;
    HRESULT hr=SHGetKnownFolderPath(&FOLDERID_Programs,KF_FLAG_CREATE,NULL,&folder);
    if(SUCCEEDED(hr))hr=CoCreateInstance(&CLSID_ShellLink,NULL,CLSCTX_INPROC_SERVER,&IID_IShellLinkW,(void**)&link);
    if(SUCCEEDED(hr))hr=IShellLinkW_SetPath(link,exe);
    if(SUCCEEDED(hr))hr=IShellLinkW_QueryInterface(link,&IID_IPersistFile,(void**)&file);
    if(SUCCEEDED(hr)){
        WCHAR path[MAX_PATH];
        if (lstrlenW(folder)+20>=MAX_PATH)hr=E_FAIL;
        else {
            lstrcpyW(path,folder);
            lstrcatW(path,L"\\Exia Connect.lnk");
            hr=IPersistFile_Save(file,path,TRUE);
        }
    }
    if(file)IPersistFile_Release(file);
    if(link)IShellLinkW_Release(link);
    if(folder)CoTaskMemFree(folder);
    if(SUCCEEDED(init))CoUninitialize();
    return SUCCEEDED(hr);
}
int connect_only(int show) {
    for (int tries = 0; tries < 50; tries++) {
        // Held until this process ends, so the next launch finds it.
        HANDLE only = CreateMutexW(NULL, FALSE, L"Local\\com.projectexia.connect");
        if (!only || GetLastError() != ERROR_ALREADY_EXISTS) return 1;
        CloseHandle(only);
        HWND running = FindWindowW(EXIA_TRAY_CLASS, NULL);
        if (running) {
            DWORD owner = 0;
            GetWindowThreadProcessId(running, &owner);
            AllowSetForegroundWindow(owner);
            if (!show || PostMessageW(running, EXIA_SHOW_MSG, 0, 0)) return 0;
        }
        Sleep(100);
    }
    return 1;
}
int connect_wait_exit(unsigned long pid, unsigned long ms) {
    HANDLE process=OpenProcess(SYNCHRONIZE,FALSE,(DWORD)pid);
    if (!process) return GetLastError()==ERROR_INVALID_PARAMETER;
    DWORD result=WaitForSingleObject(process,(DWORD)ms);
    CloseHandle(process);
    return result==WAIT_OBJECT_0;
}

// Balloon notices come from the tray icon: no app identity, extra process or COM toast server.
void connect_notify_setup(int ask) {(void)ask;}
int connect_notify_state(void) {
    DWORD value = 1, size = sizeof(value);
    if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\Microsoft\\Windows\\CurrentVersion\\PushNotifications",
                     L"ToastEnabled", RRF_RT_REG_DWORD, NULL, &value, &size) == ERROR_SUCCESS && value == 0)
        return 2;
    return 1;
}
void connect_notify(const char *title, const char *body) {
    if (!added || !tray_window) return;
    NOTIFYICONDATAW *note = HeapAlloc(GetProcessHeap(), HEAP_ZERO_MEMORY, sizeof(*note));
    if (!note) return;
    if (!MultiByteToWideChar(CP_UTF8, 0, title, -1, note->szInfoTitle, ARRAYSIZE(note->szInfoTitle)))
        note->szInfoTitle[ARRAYSIZE(note->szInfoTitle) - 1] = 0;
    if (!MultiByteToWideChar(CP_UTF8, 0, body, -1, note->szInfo, ARRAYSIZE(note->szInfo)))
        note->szInfo[ARRAYSIZE(note->szInfo) - 1] = 0;
    if (!PostMessageW(tray_window, EXIA_NOTIFY_MSG, 0, (LPARAM)note)) HeapFree(GetProcessHeap(), 0, note);
}

static const wchar_t *LOGIN_NAME = L"Exia Connect";
static const wchar_t *LOGIN_RUN = L"Software\\Microsoft\\Windows\\CurrentVersion\\Run";
static const wchar_t *LOGIN_APPROVED = L"Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
int connect_login_state(void) {
    if (RegGetValueW(HKEY_CURRENT_USER, LOGIN_RUN, LOGIN_NAME, RRF_RT_REG_SZ, NULL, NULL, NULL) != ERROR_SUCCESS) return 0;
    BYTE value[16] = {0};
    DWORD size = sizeof(value);
    LSTATUS read = RegGetValueW(HKEY_CURRENT_USER, LOGIN_APPROVED, LOGIN_NAME, RRF_RT_REG_BINARY, NULL, value, &size);
    return read == ERROR_SUCCESS && (value[0] & 1) ? 2 : 1;
}
int connect_login_set(int on) {
    RegDeleteKeyValueW(HKEY_CURRENT_USER, LOGIN_APPROVED, LOGIN_NAME);
    if (!on) {
        LSTATUS gone = RegDeleteKeyValueW(HKEY_CURRENT_USER, LOGIN_RUN, LOGIN_NAME);
        return gone == ERROR_SUCCESS || gone == ERROR_FILE_NOT_FOUND;
    }
    wchar_t command[1024];
    command[0] = L'"';
    DWORD length = GetModuleFileNameW(NULL, command + 1, 1000);
    if (!length || length >= 1000) return 0;
    lstrcpyW(command + 1 + length, L"\" --hidden");
    return RegSetKeyValueW(HKEY_CURRENT_USER, LOGIN_RUN, LOGIN_NAME, REG_SZ, command,
                           (DWORD)((lstrlenW(command) + 1) * sizeof(wchar_t))) == ERROR_SUCCESS;
}
void connect_login_settings(void) {}
