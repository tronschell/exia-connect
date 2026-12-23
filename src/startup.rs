unsafe extern "C" {
    fn connect_login_state() -> i32;
    fn connect_login_set(on: i32) -> i32;
    fn connect_login_settings();
    #[cfg(target_os = "macos")]
    fn connect_login_launch() -> i32;
}

const PREFERENCE: &str = ".exia-connect-login";

pub fn on() -> bool {
    unsafe { connect_login_state() == 1 }
}

pub fn set(on: bool) -> bool {
    crate::notice::write(PREFERENCE, if on { b"on" } else { b"off" });
    let done = unsafe { connect_login_set(on as i32) != 0 };
    if on && !self::on() {
        unsafe { connect_login_settings() }
    }
    done
}

pub fn first() {
    let asked = std::env::home_dir().is_none_or(|h| h.join(PREFERENCE).exists());
    if asked || !crate::setup::running_managed() {
        return;
    }
    if unsafe { connect_login_set(1) != 0 } {
        crate::notice::write(PREFERENCE, b"on");
    }
}

#[cfg(target_os = "macos")]
pub fn launched_at_login() -> bool {
    unsafe { connect_login_launch() != 0 }
}
#[cfg(not(target_os = "macos"))]
pub fn launched_at_login() -> bool {
    false
}
