//! What Connect last read from each Apple TV. Every question Connect asks can
//! switch a sleeping TV on, so it asks once and then answers from here.

use crate::{
    device::Device,
    notice,
    service::{Copy, is_open, since},
};
use anyhow::{Result, bail};
use std::{
    collections::HashMap,
    time::{Duration, SystemTime},
};

const STORE: &str = ".exia-connect-tvs";
const MINUTE: Duration = Duration::from_secs(60);
const PATIENCE: Duration = Duration::from_secs(6 * 3600);

#[derive(serde::Serialize, serde::Deserialize, Clone, Default)]
struct Memory {
    asked: Option<String>,
    copy: Option<Copy>,
    read: Option<SystemTime>,
    failed: Option<SystemTime>,
}
impl Memory {
    fn answers(&self, bundle: Option<&str>) -> bool {
        let found = self.copy.as_ref().map(|c| c.bundle.as_str());
        self.read.is_some()
            && match bundle {
                Some(b) => {
                    self.asked.as_deref() == Some(b)
                        || found == Some(b)
                        || self.asked.is_none() && found.is_none()
                }
                None => self.asked.is_none() || found.is_some(),
            }
    }
}

pub struct Tvs(HashMap<String, Memory>);
impl Tvs {
    pub fn load() -> Self {
        let read = std::env::home_dir().and_then(|h| std::fs::read(h.join(STORE)).ok());
        Self(read.and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default())
    }
    pub fn recall(
        &self,
        d: &Device,
        bundle: Option<&str>,
        due: bool,
    ) -> Option<Result<Option<Copy>>> {
        let m = self.0.get(&notice::key(d))?;
        let answers = m.answers(bundle);
        let patience = if is_open() { MINUTE } else { PATIENCE };
        if m.failed.is_some_and(|t| since(t) < patience) {
            return Some(if answers && !due { Ok(m.copy.clone()) } else { asleep() });
        }
        let fresh = m.read.is_some_and(|t| since(t) < MINUTE);
        (answers && m.failed.is_none() && (fresh || !due)).then(|| Ok(m.copy.clone()))
    }
    pub fn note(&mut self, d: &Device, asked: Option<String>, found: &Result<Option<Copy>>) {
        let m = self.0.entry(notice::key(d)).or_default();
        let now = Some(SystemTime::now());
        match found {
            Ok(copy) => {
                let failed = now.filter(|_| copy.as_ref().is_some_and(|c| !c.known));
                *m = Memory { asked, copy: copy.clone(), read: now, failed };
            }
            Err(_) => m.failed = now,
        }
        self.save();
    }
    pub fn forget(&mut self) {
        self.0.clear();
        self.save();
    }
    fn save(&self) {
        if let Ok(data) = serde_json::to_vec(&self.0) {
            notice::write(STORE, &data);
        }
    }
}

fn asleep() -> Result<Option<Copy>> {
    bail!("Wake your Apple TV to check Exia.")
}
