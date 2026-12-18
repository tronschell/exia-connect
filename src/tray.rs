use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::c_void;

unsafe extern "C" {
    fn connect_tray_clear();
    fn connect_tray_row(
        kind: i32,
        name: *const std::ffi::c_char,
        state: *const std::ffi::c_char,
        update: i32,
    );
    fn connect_tray_start(handle: *mut c_void) -> i32;
    fn connect_tray_hide() -> i32;
    fn connect_tray_reveal();
    fn connect_tray_busy(busy: i32);
    fn connect_tray_visible() -> i32;
    fn connect_wait_exit(pid: u32, ms: u32) -> i32;
    #[cfg(target_os = "macos")]
    fn connect_tray_show();
}

// The native controls and these calls stay on the window's main thread.
pub fn start(window: &Window) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let ptr = match handle.as_raw() {
        #[cfg(target_os = "macos")]
        RawWindowHandle::AppKit(v) => v.ns_view.as_ptr(),
        #[cfg(windows)]
        RawWindowHandle::Win32(v) => v.hwnd.get() as *mut c_void,
        _ => return false,
    };
    unsafe { connect_tray_start(ptr) != 0 }
}
pub fn hide() -> bool {
    unsafe { connect_tray_hide() != 0 }
}
pub fn collapse() -> bool {
    if !hide() {
        return false;
    }
    unsafe {
        connect_tray_reveal();
    }
    true
}
pub fn visible() -> bool {
    unsafe { connect_tray_visible() != 0 }
}
pub fn wait_exit(pid: u32, ms: u32) -> bool {
    unsafe { connect_wait_exit(pid, ms) != 0 }
}
pub fn busy(value: bool) {
    unsafe { connect_tray_busy(value as i32) }
}
#[cfg(target_os = "macos")]
pub fn reopen(_: &mut gpui_kit::App) {
    unsafe { connect_tray_show() }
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
