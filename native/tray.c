#define UNICODE
#define _UNICODE
#define COBJMACROS
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <commctrl.h>
#include <shellapi.h>
#include <shlobj.h>
#include <shobjidl.h>

#define EXIA_TRAY_MSG (WM_APP + 0x375)
#define EXIA_NOTIFY_MSG (WM_APP + 0x376)
#define EXIA_SHOW_MSG (WM_APP + 0x377)
#define EXIA_TRAY_CLASS L"ExiaConnectTray"
static UINT taskbar_created;
static NOTIFYICONDATAW icon;
static BOOL busy, added, offer_update;

typedef struct {
    WCHAR text[256];
    int kind;
    BOOL update;
} DeviceRow;
static DeviceRow devices[64];
static int device_count;
void connect_tray_clear(void) {device_count=0;}
void connect_tray_row(int kind,const char *label,const char *state,int yellow) {
    if (device_count >= (int)ARRAYSIZE(devices)) return;
    DeviceRow *row=&devices[device_count];
    row->kind=kind;
    row->update=yellow;
    WCHAR *line=row->text;
    int used=MultiByteToWideChar(CP_UTF8,0,label,-1,line,140);
    if(!used)return;
    line[used-1]=L'\t';
    if(MultiByteToWideChar(CP_UTF8,0,state,-1,line+used,116))device_count++;
}
// Keep native menu text, keyboard navigation and screen reader labels. A small
// glyph identifies the device and marks available updates in Exia yellow.
static HBITMAP device_symbol(const DeviceRow *row) {
    BITMAPINFO info = {0};
    info.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    info.bmiHeader.biWidth = 16;
    info.bmiHeader.biHeight = -16;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    DWORD *pixels = NULL;
    HBITMAP image = CreateDIBSection(NULL,&info,DIB_RGB_COLORS,(void**)&pixels,NULL,0);
    if (!image) return NULL;
    COLORREF color = row->update ? RGB(244,196,48) : GetSysColor(COLOR_MENUTEXT);
    DWORD ink = 0xff000000u | ((DWORD)GetRValue(color)<<16) |
                ((DWORD)GetGValue(color)<<8) | GetBValue(color);
    int left = row->kind==2 ? 0 : (row->kind==1 ? 2 : 4);
    int top = row->kind==2 ? 3 : 1;
    int right = 15-left, bottom = row->kind==2 ? 12 : 14;
    for(int y=0;y<16;y++) for(int x=0;x<16;x++) {
        BOOL outline = ((x==left || x==right) && y>top && y<bottom) ||
                       ((y==top || y==bottom) && x>left && x<right);
        BOOL mark = row->kind==2 ? (y==14 && x>=5 && x<=10) :
                                   (y==12 && (x==7 || x==8));
        pixels[16*y+x] = (outline || mark) ? ink : 0;
    }
    return image;
}
// Rust opens the window on request. The icon has its own hidden window, so
// Connect drops the app window and its graphics memory while it sits in the tray.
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
        if (lp == WM_LBUTTONUP || lp == NIN_SELECT || lp == NIN_KEYSELECT || lp == WM_RBUTTONUP || lp == WM_CONTEXTMENU) {
            POINT p;
            NOTIFYICONIDENTIFIER item = {0};
            item.cbSize = sizeof(item);
            item.hWnd = w;
            item.uID = icon.uID;
            RECT bounds;
            if (lp == NIN_KEYSELECT && SUCCEEDED(Shell_NotifyIconGetRect(&item, &bounds))) {
                p.x = (bounds.left + bounds.right) / 2;
                p.y = bounds.top;
            } else {
                GetCursorPos(&p);
            }
            HMENU menu=CreatePopupMenu();
            if (!menu) return 0;
            if (!device_count) AppendMenuW(menu,MF_STRING|MF_GRAYED,0,L"No connected devices");
            HBITMAP symbols[ARRAYSIZE(devices)] = {0};
            int count = device_count;
            for (int i=0;i<count;i++) {
                AppendMenuW(menu,MF_STRING|MF_GRAYED,10+i,devices[i].text);
                symbols[i]=device_symbol(&devices[i]);
                if (symbols[i]) {
                    MENUITEMINFOW info = {0};
                    info.cbSize=sizeof(info);
                    info.fMask=MIIM_BITMAP;
                    info.hbmpItem=symbols[i];
                    SetMenuItemInfoW(menu,10+i,FALSE,&info);
                }
            }
            AppendMenuW(menu,MF_SEPARATOR,0,NULL);
            if (offer_update && !busy) AppendMenuW(menu,MF_STRING,3,L"Update All");
            AppendMenuW(menu,MF_STRING,1,L"Open Exia Connect");
            AppendMenuW(menu,MF_STRING | (busy ? MF_GRAYED : 0),2,L"Quit Exia Connect");
            SetForegroundWindow(w);
            int cmd=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_RIGHTBUTTON,p.x,p.y,0,w,NULL);
            DestroyMenu(menu);
            for (int i=0;i<count;i++) if (symbols[i]) DeleteObject(symbols[i]);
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
void connect_tray_reveal(void) {
    if(added) PostMessageW(tray_window, EXIA_TRAY_MSG, icon.uID, NIN_KEYSELECT);
}
void connect_tray_busy(int value) {busy=value!=0;}
void connect_tray_update_all(int value) {offer_update=value!=0;}
void connect_window_front(void *handle) {
    HWND w=(HWND)handle;
    ShowWindow(w, IsIconic(w) ? SW_RESTORE : SW_SHOW);
    SetForegroundWindow(w);
}
void connect_window_lean(void *handle) {(void)handle;}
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
// One Connect per person. Opening it again shows the window of the one in the tray.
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
