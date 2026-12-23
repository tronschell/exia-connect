use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use idevice::{
    IdeviceService,
    heartbeat::HeartbeatClient,
    installation_proxy::InstallationProxyClient,
    lockdown::LockdownClient,
    misagent::MisagentClient,
    provider::IdeviceProvider,
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice, UsbmuxdListenEvent},
};
use plist::Value;
use std::{
    cmp::Ordering,
    time::{Duration, SystemTime},
};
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
    pub fn wireless(&self) -> bool {
        self.handle
            .as_ref()
            .is_some_and(|d| matches!(d.connection_type, Connection::Network(_)))
    }
    pub async fn answers(&self) -> bool {
        let Some(handle) = self.handle.clone() else {
            return false;
        };
        matches!(timeout(Duration::from_secs(6), inspect(handle)).await, Ok(Ok(Some(_))))
    }
    pub fn awake(&self) -> Awake {
        Awake(self.wireless().then(|| {
            let device = self.clone();
            tokio::spawn(async move {
                loop {
                    let _ = device.beat().await;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            })
        }))
    }
    async fn beat(&self) -> Result<()> {
        let provider = self.provider()?;
        let mut client =
            timeout(Duration::from_secs(8), HeartbeatClient::connect(&provider)).await??;
        let mut wait = 15;
        loop {
            wait = client.get_marco(wait + 5).await?;
            client.send_polo().await?;
        }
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
    pub async fn found(&self) -> Result<Option<(String, (String, String))>> {
        if self.link.is_some() {
            return crate::tv::found(self).await;
        }
        #[cfg(target_os = "macos")]
        if self.handle.is_none() {
            let record = core_device(&["device", "info", "apps", "--device", self.id()])?;
            let apps = record["apps"]
                .as_array()
                .context("Unable to read installed apps.")?;
            return Ok(newest(apps.iter().filter_map(|v| {
                Some((
                    v["bundleIdentifier"].as_str()?.to_owned(),
                    (
                        v["version"].as_str()?.to_owned(),
                        v["bundleVersion"].as_str()?.to_owned(),
                    ),
                ))
            })));
        }
        timeout(Duration::from_secs(12), async {
            let mut proxy = InstallationProxyClient::connect(&self.provider()?).await?;
            browse(&mut proxy).await
        })
        .await
        .context("Unlock your device and reconnect it to check Exia.")?
    }
    pub async fn set_wireless(&self, on: bool) -> Result<bool> {
        const KEY: &str = "EnableWifiConnections";
        const DOMAIN: Option<&str> = Some("com.apple.mobile.wireless_lockdown");
        timeout(Duration::from_secs(8), async {
            let provider = self.provider()?;
            let mut lock = LockdownClient::connect(&provider).await?;
            lock.start_session(&provider.get_pairing_file().await?)
                .await?;
            let now = lock.get_value(Some(KEY), DOMAIN).await.ok();
            if now.and_then(|v| v.as_boolean()).unwrap_or(false) == on {
                return Ok(false);
            }
            lock.set_value(KEY, Value::Boolean(on), DOMAIN).await?;
            Ok(true)
        })
        .await?
    }
    pub async fn expires(&self, bundle: &str) -> Result<Option<SystemTime>> {
        if self.link.is_some() {
            return crate::tv::expires(self, bundle).await;
        }
        #[cfg(target_os = "macos")]
        if self.handle.is_none() {
            let record = core_device(&[
                "device",
                "profile",
                "list",
                "--device",
                self.id(),
                "--type",
                "provisioning",
            ])?;
            let name = format!(": {bundle}");
            return Ok(record["provisioningProfiles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["name"].as_str().is_some_and(|n| n.ends_with(&name)))
                .filter_map(|p| {
                    let (date, _) = p["expirationDate"].as_str()?.split_once(['.', 'Z'])?;
                    plist::Date::from_xml_format(&format!("{date}Z"))
                        .ok()
                        .map(SystemTime::from)
                })
                .max());
        }
        timeout(Duration::from_secs(12), async {
            let mut agent = MisagentClient::connect(&self.provider()?).await?;
            Ok(latest_profile(&agent.copy_all().await?, bundle))
        })
        .await
        .context("Unlock your device and reconnect it to check Exia.")?
    }
}

pub struct Awake(Option<tokio::task::JoinHandle<()>>);
impl Drop for Awake {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}

pub async fn watch(found: tokio::sync::mpsc::Sender<UsbmuxdDevice>) {
    loop {
        if let Ok(mut mux) = UsbmuxdConnection::default().await
            && let Ok(mut events) = mux.listen().await
        {
            while let Some(Ok(event)) = events.next().await {
                if let UsbmuxdListenEvent::Connected(d) = event {
                    let _ = found.send(d).await;
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

fn signed(bundle: &str) -> bool {
    bundle
        .strip_prefix(crate::release::BASE)
        .and_then(|v| v.strip_prefix('.'))
        .is_some_and(|team| {
            team.len() == 10
                && team
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
}

fn newest(
    apps: impl Iterator<Item = (String, (String, String))>,
) -> Option<(String, (String, String))> {
    apps.filter(|(bundle, _)| signed(bundle)).max_by(|a, b| {
        crate::release::order(&a.1, &b.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| b.0.cmp(&a.0))
    })
}

pub async fn browse(
    proxy: &mut InstallationProxyClient,
) -> Result<Option<(String, (String, String))>> {
    let mut options = plist::Dictionary::new();
    options.insert("ApplicationType".into(), "User".into());
    options.insert(
        "ReturnAttributes".into(),
        Value::Array(
            [
                "CFBundleIdentifier",
                "CFBundleShortVersionString",
                "CFBundleVersion",
            ]
            .map(Value::from)
            .to_vec(),
        ),
    );
    let apps = proxy.browse(Some(options.into())).await?;
    Ok(newest(apps.iter().filter_map(|app| {
        let app = app.as_dictionary()?;
        let key = |name: &str| app.get(name).and_then(Value::as_string).map(str::to_owned);
        Some((
            key("CFBundleIdentifier")?,
            (key("CFBundleShortVersionString")?, key("CFBundleVersion")?),
        ))
    })))
}

pub fn latest_profile(profiles: &[Vec<u8>], bundle: &str) -> Option<SystemTime> {
    let find = |data: &[u8], mark: &[u8]| data.windows(mark.len()).position(|w| w == mark);
    profiles
        .iter()
        .filter_map(|data| {
            let start = find(data, b"<?xml")?;
            let end = start + find(&data[start..], b"</plist>")? + b"</plist>".len();
            let profile: Value = plist::from_bytes(&data[start..end]).ok()?;
            let profile = profile.as_dictionary()?;
            let (_, id) = profile
                .get("Entitlements")?
                .as_dictionary()?
                .get("application-identifier")?
                .as_string()?
                .split_once('.')?;
            (id == bundle)
                .then(|| profile.get("ExpirationDate")?.as_date())
                .flatten()
                .map(SystemTime::from)
        })
        .max()
}

pub async fn inspect(raw: UsbmuxdDevice) -> Result<Option<Device>> {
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

pub struct Found {
    pub devices: Vec<Device>,
    pub locked: bool,
}

pub async fn list() -> Result<Found> {
    let service = if cfg!(windows) {
        "Open Apple Devices so this PC can see your iPhone or iPad."
    } else {
        "This Mac’s device support isn’t answering. Restart your Mac."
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
    let mut locked = false;
    while let Some(result) = work.join_next().await {
        match result {
            Ok((_, Ok(Ok(Some(device))))) => devices.push(device),
            Ok((_, Ok(Ok(None)))) => (),
            Ok((cable, _)) => locked |= cable,
            Err(_) => (),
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
    Ok(Found { devices, locked })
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
