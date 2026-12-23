use crate::{
    device::{Device, Handle},
    notice,
};
use std::{collections::HashSet, net::SocketAddr};

const PREFERENCE: &str = ".exia-connect-wifi";

#[derive(serde::Serialize, serde::Deserialize)]
struct Store {
    on: bool,
    #[serde(default)]
    devices: Vec<String>,
    #[serde(default)]
    met: Vec<Met>,
}
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq)]
struct Met {
    id: String,
    name: String,
    os: String,
    ipad: bool,
    addr: Option<SocketAddr>,
}

pub struct Wireless {
    store: Store,
    done: HashSet<String>,
}

fn load() -> Store {
    std::env::home_dir()
        .and_then(|h| std::fs::read(h.join(PREFERENCE)).ok())
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or(Store {
            on: true,
            devices: vec![],
            met: vec![],
        })
}

pub fn preference() -> bool {
    load().on
}

impl Wireless {
    pub fn load() -> Self {
        Self {
            store: load(),
            done: HashSet::new(),
        }
    }
    pub fn on(&self) -> bool {
        self.store.on
    }
    fn save(&self) -> bool {
        serde_json::to_vec(&self.store).is_ok_and(|data| notice::write(PREFERENCE, &data))
    }
    pub fn set(&mut self, on: bool) -> bool {
        self.store.on = on;
        self.done.clear();
        self.save()
    }
    pub fn met(&self) -> Vec<Device> {
        let met = self.store.met.iter().filter(|_| self.store.on);
        met.map(|m| Device {
            id: m.id.clone(),
            handle: m.addr.map(|a| Handle::Direct(m.id.clone(), a)),
            beat: None,
            awake: None,
            name: m.name.clone(),
            os: m.os.clone(),
            ipad: m.ipad,
            tv: false,
            link: None,
        })
        .collect()
    }
    pub fn meet(&mut self, d: &Device, addr: Option<SocketAddr>) {
        let before = self.store.met.iter().find(|m| m.id == d.id);
        let addr = addr.or(before.and_then(|m| m.addr));
        let met = Met {
            id: d.id.clone(),
            name: d.name.clone(),
            os: d.os.clone(),
            ipad: d.ipad,
            addr,
        };
        if !self.store.met.contains(&met) {
            self.store.met.retain(|m| m.id != d.id);
            self.store.met.push(met);
            self.save();
        }
    }
    pub fn moved(&mut self, id: &str, addr: SocketAddr) {
        if let Some(met) = self.store.met.iter_mut().find(|m| m.id == id && m.addr != Some(addr)) {
            met.addr = Some(addr);
            self.save();
        }
    }
    pub fn part(&mut self, d: &Device) {
        let before = self.store.met.len();
        self.store.met.retain(|m| m.id != d.id);
        if self.store.met.len() != before {
            self.save();
        }
    }
    pub async fn update(&mut self, d: &Device) {
        let key = notice::key(d);
        let ours = self.store.devices.contains(&key);
        if d.tv || !d.usb() || self.done.contains(&key) || !(self.store.on || ours) {
            return;
        }
        let Ok(changed) = d.set_wireless(self.store.on).await else {
            return;
        };
        self.done.insert(key.clone());
        if self.store.on && changed && !ours {
            self.store.devices.push(key);
            self.save();
        } else if !self.store.on {
            self.store.devices.retain(|k| *k != key);
            self.save();
        }
    }
}
