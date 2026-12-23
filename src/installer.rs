use crate::{
    account::Account,
    device::{self, Device},
    release::{self, Package, Platform, Release, Transfer},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    cmp::Ordering,
    fs::File,
    time::{Duration, SystemTime},
};

fn lock() -> Result<File> {
    let path = std::env::home_dir()
        .context("Missing home directory.")?
        .join(".exia-connect.lock");
    crate::install_lock::acquire(
        &path,
        "Another Exia install is running. Try again when it finishes.",
    )
}

const DAY: Duration = Duration::from_secs(86400);
const MINUTE: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct Away;
impl std::fmt::Display for Away {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Your selected device disconnected. Unlock it, reconnect and try again.")
    }
}
impl std::error::Error for Away {}
#[derive(Debug)]
pub struct Changed;
impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The installed app changed. Review it and retry.")
    }
}
impl std::error::Error for Changed {}

pub struct Ready {
    package: Package,
    release: Release,
    bundle: String,
    before: Option<(String, String)>,
    expires: SystemTime,
    signed: SystemTime,
}
impl Ready {
    pub fn fresh(&self) -> bool {
        crate::service::since(self.signed) < DAY
    }
    pub fn fits(&self, r: &Release, bundle: &str) -> bool {
        self.fresh() && self.release == *r && self.bundle == bundle
    }
}

pub async fn prepare(
    device: &Device,
    r: &Release,
    signer: &mut Account,
    renewing: Option<SystemTime>,
    progress: impl Fn(&'static str, Option<Transfer>),
) -> Result<Ready> {
    let bundle = signer.bundle();
    r.check(if device.tv {
        Platform::Tv
    } else {
        Platform::Ios
    })?;
    ensure!(
        bundle != release::BASE,
        "Choose a separate signing identity."
    );
    let _guard = lock()?;
    ensure!(
        r.supports(&device.os),
        "Update your device to {} or later.",
        r.min_os
    );
    let before = if renewing.is_some() {
        Some((r.version.clone(), r.build.clone()))
    } else {
        progress("Finding It", None);
        let before = device::reacquire(device).await?.installed(&bundle).await?;
        if let Some((v, b)) = &before {
            ensure!(
                r.compare(v, b)? != Ordering::Less,
                "This device has a newer version. It was left untouched."
            );
        }
        before
    };
    let package = release::prepare(r, |n| progress("Downloading", Some(n))).await?;
    progress("Signing", None);
    let app = &package.bundle;
    let expires = tokio::time::timeout(Duration::from_secs(180), signer.sign(device, app))
        .await
        .context("Signing timed out. Check the connection to Apple and retry.")??;
    if let Some(previous) = renewing {
        ensure!(
            expires > previous
                && expires
                    .duration_since(SystemTime::now())
                    .unwrap_or_default()
                    > 3 * DAY,
            "Apple has not issued a longer profile yet."
        );
    }
    ensure!(expires > SystemTime::now(), "The signing profile expired.");
    let meta = plist::Value::from_file(app.join("Info.plist"))?;
    ensure!(
        meta.as_dictionary()
            .and_then(|d| d.get("CFBundleIdentifier"))
            .and_then(plist::Value::as_string)
            == Some(&bundle),
        "Exia's signed app identifier changed."
    );
    Ok(Ready {
        package,
        release: r.clone(),
        bundle,
        before,
        expires,
        signed: SystemTime::now(),
    })
}

pub async fn deliver(
    device: &Device,
    ready: &Ready,
    renewing: bool,
    progress: impl Fn(&'static str, Option<Transfer>),
) -> Result<SystemTime> {
    let _guard = lock()?;
    let (r, bundle) = (&ready.release, &ready.bundle);
    ensure!(ready.before == device.installed(bundle).await?, Changed);
    if renewing
        && let Ok(Some(expires)) = device.expires(bundle).await
        && expires + MINUTE >= ready.expires
    {
        return Ok(expires);
    }
    progress("Installing", None);
    device::transfer(device, &ready.package.bundle).await?;
    progress("Checking", None);
    for _ in 0..5 {
        if let Ok(Some((v, b))) = device.installed(bundle).await
            && v == r.version
            && b == r.build
        {
            return Ok(ready.expires);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    bail!(
        "The transfer finished, but the installed version couldn’t be verified. Reconnect and check again."
    )
}
