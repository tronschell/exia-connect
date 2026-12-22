use crate::{
    device::Device,
    release::{Platform, Release},
};
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering as Order,
    ffi::CString,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

unsafe extern "C" {
    fn connect_notify(title: *const std::ffi::c_char, body: *const std::ffi::c_char);
    fn connect_notify_setup(ask: i32);
    fn connect_notify_state() -> i32;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Unknown,
    Allowed,
    Blocked,
}
pub fn setup(ask: bool) {
    unsafe { connect_notify_setup(ask as i32) }
}
pub fn permission() -> Permission {
    match unsafe { connect_notify_state() } {
        1 => Permission::Allowed,
        2 => Permission::Blocked,
        _ => Permission::Unknown,
    }
}
pub fn settings_url() -> &'static str {
    if cfg!(windows) {
        "ms-settings:notifications"
    } else {
        "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=com.projectexia.connect"
    }
}

const DAY: u64 = 86400;
const PREFERENCE: &str = ".exia-connect-notifications";
const STORE: &str = ".exia-connect-devices";
static ON: AtomicBool = AtomicBool::new(true);

// Names, versions and dates only, so a reminder can come while a device is away.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Store {
    #[serde(default)]
    devices: Vec<Known>,
    #[serde(default)]
    announced: Vec<String>,
    #[serde(default)]
    connect: Option<String>,
}
#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct Known {
    pub key: String,
    pub name: String,
    pub tv: bool,
    #[serde(default)]
    pub ipad: bool,
    pub version: String,
    build: String,
    expires: u64,
    #[serde(default)]
    sent: u8,
    #[serde(default)]
    failed: u64,
}

impl Known {
    pub fn days(&self) -> u64 {
        self.expires.saturating_sub(now()).div_ceil(DAY)
    }
}

pub struct Notices {
    store: Store,
    dirty: bool,
}

fn home(name: &str) -> Option<PathBuf> {
    std::env::home_dir().map(|h| h.join(name))
}
fn now() -> u64 {
    secs(SystemTime::now())
}
fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
pub fn key(d: &Device) -> String {
    Sha256::digest(format!("notice/{}", d.id()))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn computer() -> &'static str {
    if cfg!(windows) { "PC" } else { "Mac" }
}
pub fn write(name: &str, data: &[u8]) -> bool {
    use std::io::Write;
    let Some(path) = home(name) else { return false };
    let Some(folder) = path.parent() else { return false };
    tempfile::NamedTempFile::new_in(folder).is_ok_and(|mut file| {
        file.write_all(data).is_ok() && file.persist(&path).is_ok()
    })
}

pub fn preference() -> bool {
    let on = match home(PREFERENCE).map(std::fs::read_to_string) {
        Some(Ok(v)) => v != "off",
        _ => true,
    };
    ON.store(on, Ordering::Relaxed);
    on
}
pub fn set_preference(on: bool) -> bool {
    ON.store(on, Ordering::Relaxed);
    write(PREFERENCE, if on { b"on" } else { b"off" })
}
pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

fn post(title: &str, body: &str) {
    if !enabled() {
        return;
    }
    let clean = |s: &str| CString::new(s.replace('\0', "")).ok();
    if let (Some(title), Some(body)) = (clean(title), clean(body)) {
        unsafe { connect_notify(title.as_ptr(), body.as_ptr()) }
    }
}

impl Notices {
    pub fn load() -> Self {
        let store = home(STORE)
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default();
        Self {
            store,
            dirty: false,
        }
    }
    fn save(&mut self) {
        if self.dirty
            && let Ok(data) = serde_json::to_vec(&self.store)
            && write(STORE, &data)
        {
            self.dirty = false;
        }
    }
    pub fn started(&mut self) {
        let version = env!("CARGO_PKG_VERSION");
        if self.store.connect.as_deref() == Some(version) {
            return;
        }
        if self.store.connect.is_some() {
            let place = if cfg!(windows) { "tray" } else { "menu bar" };
            post(
                &format!("Exia Connect updated to {version}"),
                &format!("It updated itself in the {place}."),
            );
        }
        self.store.connect = Some(version.into());
        self.dirty = true;
        self.save();
    }
    pub fn record(&mut self, d: &Device, r: &Release, expires: SystemTime) {
        let key = key(d);
        let expires = secs(expires);
        let entry = Known {
            key: key.clone(),
            name: d.name.clone(),
            tv: d.tv,
            ipad: d.ipad,
            version: r.version.clone(),
            build: r.build.clone(),
            expires,
            sent: 0,
            failed: 0,
        };
        match self.store.devices.iter_mut().find(|k| k.key == key) {
            Some(k) => {
                let renewed = k.expires != expires;
                if renewed || k.name != d.name || k.ipad != d.ipad || k.version != r.version || k.build != r.build {
                    let (sent, failed) = (k.sent, k.failed);
                    *k = entry;
                    if !renewed {
                        k.sent = sent;
                        k.failed = failed;
                    }
                    self.dirty = true;
                }
            }
            None => {
                self.store.devices.push(entry);
                self.dirty = true;
            }
        }
        self.save();
    }
    pub fn knows(&self, d: &Device) -> bool {
        let key = key(d);
        self.store.devices.iter().any(|k| k.key == key)
    }
    pub fn forget(&mut self, d: &Device) {
        let key = key(d);
        let before = self.store.devices.len();
        self.store.devices.retain(|k| k.key != key);
        if self.store.devices.len() != before {
            self.dirty = true;
            self.save();
        }
    }
    pub fn away(&self) -> Vec<Known> {
        let limit = now().saturating_sub(14 * DAY);
        self.store
            .devices
            .iter()
            .filter(|k| k.expires > limit)
            .cloned()
            .collect()
    }
    // Days-left reminders only for devices Connect can't renew by itself right now.
    pub fn due(&mut self, renewing: &[String], automatic: bool, wifi: bool) {
        let now = now();
        for k in &mut self.store.devices {
            let left = k.expires.saturating_sub(now);
            let level = if left == 0 {
                3
            } else if left <= DAY {
                2
            } else if left <= 3 * DAY {
                1
            } else {
                continue;
            };
            if k.sent >= level || renewing.contains(&k.key) {
                continue;
            }
            k.sent = level;
            self.dirty = true;
            let days = left.div_ceil(DAY);
            let title = match level {
                3 => format!("Exia expired on {}", k.name),
                _ if days == 1 => format!("1 day left on {}", k.name),
                _ => format!("{days} days left on {}", k.name),
            };
            let body = if level == 3 {
                if k.tv {
                    "Turn on the Apple TV and choose Renew in Exia Connect. Your library is still there.".to_owned()
                } else {
                    format!(
                        "Connect it to this {} and choose Renew. Your library is still there.",
                        computer()
                    )
                }
            } else if !automatic {
                "Open Exia Connect to renew.".to_owned()
            } else if k.tv {
                format!(
                    "Turn on the Apple TV, on this {}’s network, so Exia renews.",
                    computer()
                )
            } else {
                format!(
                    "Plug it into this {}{} so Exia renews.",
                    computer(),
                    if wifi { ", or unlock it on the same Wi-Fi," } else { "" }
                )
            };
            post(&title, &body);
        }
        self.save();
    }
    pub fn failed(&mut self, d: &Device, reason: &str) {
        let key = key(d);
        let today = now() / DAY;
        let Some(k) = self.store.devices.iter_mut().find(|k| k.key == key) else {
            return;
        };
        if k.failed == today {
            return;
        }
        k.failed = today;
        self.dirty = true;
        self.save();
        let reason = reason.trim_end_matches('.');
        post(
            &format!("Couldn’t renew Exia on {}", d.name),
            &format!("{reason}. Connect tries again in an hour."),
        );
    }
    pub fn releases(&mut self, available: &[&Release]) {
        let mut fresh = vec![];
        let mut newest = None;
        let mut behind: Vec<String> = vec![];
        for r in available {
            let tv = r.platform == Platform::Tv;
            let id = format!("{}/{}/{}", if tv { "tv" } else { "ios" }, r.version, r.build);
            let mine: Vec<&Known> = self.store.devices.iter().filter(|k| k.tv == tv).collect();
            if mine.is_empty() || self.store.announced.contains(&id) {
                continue;
            }
            fresh.push(id);
            for k in mine {
                if matches!(r.compare(&k.version, &k.build), Ok(Order::Greater)) {
                    newest.get_or_insert(r.version.clone());
                    behind.push(k.name.clone());
                }
            }
        }
        if fresh.is_empty() {
            return;
        }
        self.store.announced.extend(fresh);
        let extra = self.store.announced.len().saturating_sub(12);
        self.store.announced.drain(..extra);
        self.dirty = true;
        self.save();
        let Some(newest) = newest else { return };
        match behind.as_slice() {
            [] => {}
            [one] => post(
                &format!("Exia {newest} is ready"),
                &format!("Open Exia Connect to update {one}."),
            ),
            many => post(
                &format!("Exia {newest} is ready"),
                &format!("Update All puts it on your {} devices.", many.len()),
            ),
        }
    }
}
