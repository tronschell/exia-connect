use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ffi::c_void, sync::OnceLock};

unsafe extern "C" {
    fn connect_tray_clear();
    fn connect_tray_row(
        kind: i32,
        name: *const std::ffi::c_char,
        state: *const std::ffi::c_char,
        update: i32,
    );
    fn connect_tray_start() -> i32;
    fn connect_tray_stop();
    fn connect_tray_reveal();
    fn connect_tray_busy(busy: i32);
    fn connect_tray_update_all(offer: i32);
    fn connect_window_front(handle: *mut c_void);
    fn connect_window_visible(handle: *mut c_void) -> i32;
    fn connect_window_lean(handle: *mut c_void);
    fn connect_release_memory();
    fn connect_wait_exit(pid: u32, ms: u32) -> i32;
    #[cfg(windows)]
    fn connect_only(show: i32) -> i32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Open,
    Quit,
    UpdateAll,
}

static REQUESTS: OnceLock<async_channel::Sender<Request>> = OnceLock::new();

// The menu bar or tray menu asks for the window or to quit. GPUI handles it on its main thread.
#[unsafe(no_mangle)]
extern "C" fn connect_tray_request(kind: i32) {
    if let Some(send) = REQUESTS.get() {
        let _ = send.try_send(match kind {
            2 => Request::Quit,
            3 => Request::UpdateAll,
            _ => Request::Open,
        });
    }
}

fn native(window: &Window) -> Option<*mut c_void> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        #[cfg(target_os = "macos")]
        RawWindowHandle::AppKit(v) => Some(v.ns_view.as_ptr()),
        #[cfg(windows)]
        RawWindowHandle::Win32(v) => Some(v.hwnd.get() as *mut c_void),
        _ => None,
    }
}

// The native controls and these calls stay on GPUI's main thread.
pub fn start() -> Option<async_channel::Receiver<Request>> {
    let (send, requests) = async_channel::unbounded();
    REQUESTS.set(send).ok()?;
    (unsafe { connect_tray_start() } != 0).then_some(requests)
}
pub fn stop() {
    unsafe { connect_tray_stop() }
}
pub fn reveal() {
    unsafe { connect_tray_reveal() }
}
pub fn front(window: &Window) {
    if let Some(handle) = native(window) {
        unsafe { connect_window_front(handle) }
    }
}
pub fn lean(window: &Window) {
    if let Some(handle) = native(window) {
        unsafe { connect_window_lean(handle) }
    }
}
pub fn visible(window: &Window) -> bool {
    native(window).is_some_and(|handle| unsafe { connect_window_visible(handle) != 0 })
}
pub fn release_memory() {
    unsafe { connect_release_memory() }
}
pub fn wait_exit(pid: u32, ms: u32) -> bool {
    unsafe { connect_wait_exit(pid, ms) != 0 }
}
// macOS brings the running copy forward by itself. On Windows a second launch hands over here.
#[cfg(windows)]
pub fn only(show: bool) -> bool {
    unsafe { connect_only(show as i32) != 0 }
}
pub fn busy(value: bool) {
    unsafe { connect_tray_busy(value as i32) }
}
pub fn update_all(offer: bool) {
    unsafe { connect_tray_update_all(offer as i32) }
}
pub fn clear() {
    unsafe {
        connect_tray_clear();
    }
}
pub fn device(device: &crate::device::Device, state: &str, update: bool) {
    use std::ffi::CString;
    let kind = if device.tv {
        2
    } else if device.ipad {
        1
    } else {
        0
    };
    let name: String = device
        .name
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect();
    #[cfg(windows)]
    let name = name.replace('&', "&&");
    if let (Ok(name), Ok(value)) = (CString::new(name), CString::new(state)) {
        // Each platform copies the two strings synchronously while building the menu.
        unsafe {
            connect_tray_row(kind, name.as_ptr(), value.as_ptr(), update as i32);
        }
    }
}
