use anyhow::{Context, Result, bail, ensure};
use idevice::{
    IdeviceService,
    installation_proxy::InstallationProxyClient,
    lockdown::LockdownClient,
    provider::IdeviceProvider,
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice},
};
use plist::Value;
use std::time::Duration;
use tokio::time::timeout;

#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub handle: Option<UsbmuxdDevice>,
    pub name: String,
    pub os: String,
    pub ipad: bool,
    pub tv: bool,
    pub link: Option<crate::tv::Link>,
}
impl Device {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn usb(&self) -> bool {
        self.handle
            .as_ref()
            .is_some_and(|d| d.connection_type == Connection::Usb)
    }
    pub fn provider(&self) -> Result<impl IdeviceProvider + use<>> {
        Ok(self
            .handle
            .as_ref()
            .context("Connect via USB.")?
            .to_provider(UsbmuxdAddr::default(), "Exia Connect"))
    }
    pub fn pairing(&self) -> bool {
        self.link.as_ref().is_some_and(|l| l.pairing)
    }
    pub async fn installed(&self, bundle: &str) -> Result<Option<(String, String)>> {
        if self.link.is_some() {
            return crate::tv::installed(self, bundle).await;
        }
        #[cfg(target_os = "macos")]
        if self.handle.is_none() {
            let record = core_device(&[
                "device",
                "info",
                "apps",
                "--device",
                self.id(),
                "--bundle-id",
                bundle,
            ])?;
            let apps = record["apps"]
                .as_array()
                .context("Unable to read installed apps.")?;
            return apps
                .iter()
                .find(|v| v["bundleIdentifier"] == bundle)
                .map(|v| {
                    Ok((
                        v["version"].as_str().context("Missing version")?.to_owned(),
                        v["bundleVersion"]
                            .as_str()
                            .context("Missing build")?
                            .to_owned(),
                    ))
                })
                .transpose();
        }
        timeout(Duration::from_secs(12), async {
            let mut proxy = InstallationProxyClient::connect(&self.provider()?).await?;
            let apps = proxy
                .get_apps(Some("User"), Some(vec![bundle.to_owned()]))
                .await?;
            let Some(app) = apps.get(bundle) else {
                return Ok(None);
            };
            let key = |name: &str| {
                app.as_dictionary()
                    .and_then(|v| v.get(name))
                    .and_then(Value::as_string)
                    .map(str::to_owned)
                    .context("Could not confirm the installed build.")
            };
            Ok(Some((
                key("CFBundleShortVersionString")?,
                key("CFBundleVersion")?,
            )))
        })
        .await
        .context("Unlock your device and reconnect it to check Exia.")?
    }
}

async fn inspect(raw: UsbmuxdDevice) -> Result<Option<Device>> {
    let provider = raw.to_provider(UsbmuxdAddr::default(), "Exia Connect");
    let mut lock = LockdownClient::connect(&provider).await?;
    lock.start_session(&provider.get_pairing_file().await?)
        .await?;
    let read = |v: Value| {
        v.as_string()
            .map(str::to_owned)
            .context("Missing device information.")
    };
    let product = read(lock.get_value(Some("ProductType"), None).await?)?;
    let ipad = product.starts_with("iPad");
    let tv = product.starts_with("AppleTV");
    if !tv && !ipad && !product.starts_with("iPhone") {
        return Ok(None);
    }
    let name = read(lock.get_value(Some("DeviceName"), None).await?)?;
    let os = read(lock.get_value(Some("ProductVersion"), None).await?)?;
    let id = read(lock.get_value(Some("UniqueDeviceID"), None).await?)?;
    ensure!(id == raw.udid, "The device changed. Reconnect it.");
    Ok(Some(Device {
        id,
        handle: Some(raw),
        name,
        os,
        ipad,
        tv,
        link: None,
    }))
}

// `locked` is what to do about a device on a cable that hasn't trusted this computer yet.
pub struct Found {
    pub devices: Vec<Device>,
    pub locked: Option<String>,
}

pub async fn list() -> Result<Found> {
    let service = if cfg!(windows) {
        "Open Apple Devices for Windows, connect by USB, unlock and tap Trust."
    } else {
        "Connect by USB, then unlock your device and click Trust in Finder."
    };
    let usb = timeout(Duration::from_secs(4), async {
        UsbmuxdConnection::default().await?.get_devices().await
    })
    .await;
    #[cfg(not(target_os = "macos"))]
    let network = crate::tv::list();
    #[cfg(target_os = "macos")]
    let network: Vec<Device> = vec![];
    let mut found = match usb {
        Ok(Ok(found)) => found,
        _ if !network.is_empty() => vec![],
        Ok(Err(e)) => return Err(e).context(service),
        Err(e) => return Err(e).context(service),
    };
    found.sort_by_key(|d| d.connection_type != Connection::Usb);
    let mut work = tokio::task::JoinSet::new();
    for d in found {
        if matches!(d.connection_type, Connection::Usb | Connection::Network(_)) {
            work.spawn(async move {
                let cable = d.connection_type == Connection::Usb;
                (cable, timeout(Duration::from_secs(6), inspect(d)).await)
            });
        }
    }
    let mut devices = Vec::new();
    let mut blocked = false;
    let mut locked = false;
    while let Some(result) = work.join_next().await {
        match result {
            Ok((_, Ok(Ok(Some(device))))) => devices.push(device),
            Ok((_, Ok(Ok(None)))) => (),
            Ok((cable, _)) => {
                blocked = true;
                locked |= cable;
            }
            Err(_) => blocked = true,
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(records) = core_device(&["list", "devices"]) {
        for record in records["devices"].as_array().into_iter().flatten() {
            let hardware = &record["hardwareProperties"];
            let info = &record["deviceProperties"];
            let link = &record["connectionProperties"];
            if hardware["reality"] != "physical" || link["pairingState"] != "paired" {
                continue;
            }
            let ipad = hardware["deviceType"] == "iPad";
            let tv = hardware["deviceType"] == "appleTV";
            if !tv && link["tunnelState"] != "connected" {
                continue;
            }
            if !ipad && !tv && hardware["deviceType"] != "iPhone" {
                continue;
            }
            if let (Some(id), Some(name), Some(os)) = (
                hardware["udid"].as_str(),
                info["name"].as_str(),
                info["osVersionNumber"].as_str(),
            ) && !devices.iter().any(|d| d.id() == id)
            {
                // A paired TV often has an idle tunnel. Confirm reachability before offering an install.
                if tv
                    && link["tunnelState"] != "connected"
                    && core_device(&["device", "info", "details", "--device", id]).is_err()
                {
                    continue;
                }
                devices.push(Device {
                    id: id.into(),
                    handle: None,
                    name: name.into(),
                    os: os.into(),
                    ipad,
                    tv,
                    link: None,
                });
            }
        }
    }
    for d in network {
        if !devices.iter().any(|v| v.id() == d.id()) {
            devices.push(d);
        }
    }
    devices.sort_by_key(|d| (d.tv, d.ipad, d.id().to_owned(), !d.usb()));
    devices.dedup_by(|a, b| a.id() == b.id());
    if devices.is_empty() && blocked {
        bail!(service)
    }
    Ok(Found {
        devices,
        locked: locked.then(|| service.to_owned()),
    })
}

pub async fn reacquire(device: &Device) -> Result<Device> {
    list()
        .await?
        .devices
        .into_iter()
        .find(|d| d.id() == device.id())
        .context("Your selected device disconnected. Unlock it, reconnect and try again.")
}

#[cfg(target_os = "macos")]
fn devicectl() -> Result<std::process::Command> {
    use std::path::PathBuf;
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("DEVELOPER_DIR") {
        dirs.push(dir.into());
    }
    if let Ok(dir) = std::fs::read_link("/var/db/xcode_select_link") {
        dirs.push(dir);
    }
    dirs.push("/Applications/Xcode.app/Contents/Developer".into());
    for apps in [
        PathBuf::from("/Applications"),
        std::env::home_dir()
            .unwrap_or_default()
            .join("Applications"),
    ] {
        let mut found: Vec<PathBuf> = std::fs::read_dir(&apps)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("Xcode") && n.ends_with(".app"))
            })
            .collect();
        found.sort();
        dirs.extend(
            found
                .into_iter()
                .rev()
                .map(|p| p.join("Contents/Developer")),
        );
    }
    let dir = dirs
        .into_iter()
        .find(|d| d.join("usr/bin/devicectl").is_file())
        .context("Connect with a cable.")?;
    let mut command = std::process::Command::new("/usr/bin/xcrun");
    command.env("DEVELOPER_DIR", dir).arg("devicectl");
    Ok(command)
}

#[cfg(target_os = "macos")]
fn core_device(args: &[&str]) -> Result<serde_json::Value> {
    let output = devicectl()?
        .args(args)
        .args(["--timeout", "10", "--json-output", "-", "--quiet"])
        .output()?;
    ensure!(
        output.status.success(),
        "Unlock your device and reconnect it."
    );
    let mut data: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    Ok(data["result"].take())
}

pub async fn transfer(device: &Device, app: &std::path::Path) -> Result<()> {
    if device.link.is_some() {
        return crate::tv::transfer(device, app).await;
    }
    #[cfg(target_os = "macos")]
    if device.handle.is_none() {
        let status = devicectl()?
            .args([
                "device",
                "install",
                "app",
                "--device",
                device.id(),
                "--timeout",
                "180",
            ])
            .arg(app)
            .output()?;
        ensure!(
            status.status.success(),
            "Unlock the device, check Developer Mode and reconnect with a cable."
        );
        return Ok(());
    }
    timeout(Duration::from_secs(240),
        isideload::sideload::install::install_app(&device.provider()?,app, |_| {}))
        .await.context("Transfer timed out. Check the device before retrying.")?
        .map_err(|_|anyhow::anyhow!("Installation failed. Keep your device unlocked, check Trust and Developer Mode, then retry."))
}
