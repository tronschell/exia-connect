use crate::{
    account::Account,
    device::{self, Device},
    release::{self, Platform, Release, Transfer},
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
    let f = File::options().create(true).append(true).open(path)?;
    f.try_lock()
        .context("Another Exia install is running. Try again when it finishes.")?;
    Ok(f)
}

pub async fn install(
    device: &Device,
    r: &Release,
    signer: &mut Account,
    renewing: Option<SystemTime>,
    progress: impl Fn(&'static str, Option<Transfer>),
) -> Result<SystemTime> {
    let refresh_only = renewing.is_some();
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
    progress("Looking for your device", None);
    let mut device = device::reacquire(device).await?;
    ensure!(
        r.supports(&device.os),
        "Update your device to {} or later.",
        r.min_os
    );
    let before = device.installed(&bundle).await?;
    if let Some((v, b)) = &before {
        let cmp = r.compare(v, b)?;
        ensure!(
            cmp != Ordering::Less,
            "This device has a newer version. It was left untouched."
        );
        ensure!(
            !refresh_only || cmp == Ordering::Equal,
            "A new version is available. Review it before updating."
        );
    } else if refresh_only {
        bail!("Exia was removed. Automatic renewal stopped.");
    }
    let package = release::prepare(r, |n| progress("Downloading Exia", Some(n))).await?;
    progress("Signing for this device", None);
    let app = &package.bundle;
    let expires = tokio::time::timeout(Duration::from_secs(180), signer.sign(&device, app))
        .await
        .context("Signing timed out. Check the connection to Apple and retry.")??;
    if let Some(previous) = renewing {
        ensure!(
            expires > previous
                && expires
                    .duration_since(SystemTime::now())
                    .unwrap_or_default()
                    > Duration::from_secs(3 * 86400),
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
    device = device::reacquire(&device).await?;
    ensure!(
        before == device.installed(&bundle).await?,
        "The installed app changed. Review it and retry."
    );
    progress("Installing Exia", None);
    device::transfer(&device, app).await?;
    progress("Verifying installation", None);
    for _ in 0..5 {
        if let Ok(Some((v, b))) = device.installed(&bundle).await
            && v == r.version
            && b == r.build
        {
            return Ok(expires);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    bail!(
        "The transfer finished, but the installed version couldn’t be verified. Reconnect and check again."
    )
}
