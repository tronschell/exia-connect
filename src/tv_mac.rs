//! Macs pair Apple TVs in Xcode and install through devicectl, so Connect on a
//! Mac never reaches a TV over its own network link or ships that code.

use crate::device::Device;
use anyhow::{Result, bail};
use std::{future::Future, path::Path, time::SystemTime};

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub pairing: bool,
}

pub fn log(step: &str) {
    use std::io::Write;
    let path = std::env::temp_dir().join("exia-connect-tv.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let _ = writeln!(f, "{}.{:03} {step}", now.as_secs(), now.subsec_millis());
    }
}

pub async fn leave(_: &Device) {}

pub async fn installed(_: &Device, _: &str) -> Result<Option<(String, String)>> {
    bail!("Pair your Apple TV in Xcode.")
}

pub async fn found(_: &Device) -> Result<Option<(String, (String, String))>> {
    bail!("Pair your Apple TV in Xcode.")
}

pub async fn expires(_: &Device, _: &str) -> Result<Option<SystemTime>> {
    bail!("Pair your Apple TV in Xcode.")
}

pub async fn transfer(_: &Device, _: &Path) -> Result<()> {
    bail!("Pair your Apple TV in Xcode.")
}

pub async fn pair<F>(_: &Device, _: impl Fn() -> F) -> Result<()>
where
    F: Future<Output = String>,
{
    bail!("Pair your Apple TV in Xcode.")
}
