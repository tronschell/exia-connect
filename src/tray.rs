use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ffi::c_void, sync::OnceLock};

unsafe extern "C" {
    fn connect_tray_start() -> i32;
    fn connect_tray_stop();
    fn connect_tray_closed();
    fn connect_tray_busy(busy: i32);
    fn connect_tray_update_all(offer: i32);
    fn connect_window_front(handle: *mut c_void);
    fn connect_window_visible(handle: *mut c_void) -> i32;
    fn connect_panel_glass(handle: *mut c_void, hangs: i32);
    fn connect_panel_place(handle: *mut c_void, width: f64, height: f64, first: i32);
    fn connect_release_memory();
    fn connect_wait_exit(pid: u32, ms: u32) -> i32;
    #[cfg(windows)]
    fn connect_only(show: i32) -> i32;
    #[cfg(windows)]
    fn connect_hand_front(pid: u32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Open,
    Quit,
    UpdateAll,
    Toggle,
}

static REQUESTS: OnceLock<async_channel::Sender<Request>> = OnceLock::new();

#[unsafe(no_mangle)]
extern "C" fn connect_tray_request(kind: i32) {
    if let Some(send) = REQUESTS.get() {
        let _ = send.try_send(match kind {
            2 => Request::Quit,
            3 => Request::UpdateAll,
            4 => Request::Toggle,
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
pub fn closed() {
    unsafe { connect_tray_closed() }
}
pub fn front(window: &Window) {
    if let Some(handle) = native(window) {
        unsafe { connect_window_front(handle) }
    }
}
#[cfg(windows)]
pub fn hand_front(pid: u32) {
    unsafe { connect_hand_front(pid) }
}
pub fn glass(window: &Window, hangs: bool) {
    if let Some(handle) = native(window) {
        unsafe { connect_panel_glass(handle, hangs as i32) }
    }
}
pub fn place(window: &Window, width: f32, height: f32, first: bool) {
    if let Some(handle) = native(window) {
        unsafe { connect_panel_place(handle, width.into(), height.into(), first as i32) }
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
