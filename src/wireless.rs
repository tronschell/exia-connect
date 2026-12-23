use crate::{device::Device, notice};
use std::collections::HashSet;

const PREFERENCE: &str = ".exia-connect-wifi";

#[derive(serde::Serialize, serde::Deserialize)]
struct Store {
    on: bool,
    #[serde(default)]
    devices: Vec<String>,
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
