use anyhow::{Context, Result, ensure};
use idevice::{
    Idevice, IdeviceError, IdeviceService,
    heartbeat::HeartbeatClient,
    installation_proxy::InstallationProxyClient,
    lockdown::LockdownClient,
    misagent::MisagentClient,
    pairing_file::PairingFile,
    provider::{IdeviceProvider, UsbmuxdProvider},
    usbmuxd::{Connection, RawPacket, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice},
};
use plist::Value;
use std::{
    cmp::Ordering,
    borrow::Cow,
    net::{IpAddr, SocketAddr, SocketAddrV6},
    pin::Pin,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{mpsc, oneshot},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

const LOCKDOWN: u16 = 62078;
const AWAKE: u64 = 120;

#[derive(Clone, Debug)]
pub enum Handle {
    Mux(UsbmuxdDevice),
    Direct(String, SocketAddr),
}
impl Handle {
    fn id(&self) -> &str {
        match self {
            Self::Mux(d) => &d.udid,
            Self::Direct(id, _) => id,
        }
    }
    fn line(&self) -> Line {
        match self {
            Self::Mux(d) => Line::Mux(d.to_provider(UsbmuxdAddr::default(), "Exia Connect")),
            Self::Direct(id, addr) => Line::Direct(id.clone(), *addr),
        }
    }
}

#[derive(Debug)]
pub enum Line {
    Mux(UsbmuxdProvider),
    Direct(String, SocketAddr),
}
type Reply<T> = Pin<Box<dyn Future<Output = Result<T, IdeviceError>> + Send>>;
impl IdeviceProvider for Line {
    fn connect(&self, port: u16) -> Reply<Idevice> {
        match self {
            Self::Mux(p) => p.connect(port),
            Self::Direct(_, addr) => {
                let mut addr = *addr;
                addr.set_port(port);
                Box::pin(async move {
                    Ok(Idevice::new(Box::new(dial(addr, 4).await?), "Exia Connect"))
                })
            }
        }
    }
    fn label(&self) -> &str {
        "Exia Connect"
    }
    fn get_pairing_file(&self) -> Reply<PairingFile> {
        match self {
            Self::Mux(p) => p.get_pairing_file(),
            Self::Direct(id, _) => {
                let id = id.clone();
                Box::pin(async move {
                    UsbmuxdConnection::default().await?.get_pair_record(&id).await
                })
            }
        }
    }
}
async fn dial(addr: SocketAddr, secs: u64) -> std::io::Result<TcpStream> {
    timeout(Duration::from_secs(secs), TcpStream::connect(addr))
        .await
        .map_err(|_| std::io::ErrorKind::TimedOut)?
}

#[derive(Debug)]
pub struct Beat(JoinHandle<()>);
impl Drop for Beat {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Assertion(Idevice);
impl IdeviceService for Assertion {
    fn service_name() -> Cow<'static, str> {
        "com.apple.mobile.assertion_agent".into()
    }
    async fn from_stream(idevice: Idevice) -> Result<Self, IdeviceError> {
        Ok(Self(idevice))
    }
}
impl Assertion {
    async fn ask(&mut self, secs: u64) -> Result<()> {
        let mut ask = plist::Dictionary::new();
        ask.insert("CommandKey".into(), "CommandCreateAssertion".into());
        ask.insert("AssertionTypeKey".into(), "AMDPowerAssertionTypeWirelessSync".into());
        ask.insert("AssertionNameKey".into(), "Exia Connect".into());
        ask.insert("AssertionTimeoutKey".into(), secs.into());
        let mut body = vec![];
        plist::to_writer_xml(&mut body, &ask)?;
        self.0.send_raw(&(body.len() as u32).to_be_bytes()).await?;
        self.0.send_raw(&body).await?;
        let size = self.0.read_raw(4).await?;
        let size = u32::from_be_bytes([size[0], size[1], size[2], size[3]]);
        ensure!(size < 1 << 16, "Unexpected device message.");
        self.0.read_raw(size as usize).await?;
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub handle: Option<Handle>,
    pub beat: Option<Arc<Beat>>,
    pub awake: Option<Arc<Beat>>,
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
        matches!(&self.handle, Some(Handle::Mux(d)) if d.connection_type == Connection::Usb)
    }
    pub fn wireless(&self) -> bool {
        self.handle.is_some() && !self.usb()
    }
    pub fn direct(&self) -> bool {
        matches!(&self.handle, Some(Handle::Direct(..)))
    }
    pub async fn answers(&self) -> bool {
        let Some(handle) = self.handle.clone() else {
            return false;
        };
        matches!(timeout(Duration::from_secs(6), inspect(handle)).await, Ok(Ok(Some(_))))
    }
    pub async fn hold(&self) -> Device {
        let Some(Handle::Direct(id, _)) = &self.handle else {
            return self.clone();
        };
        if self.beat.is_some() {
            return self.clone();
        }
        let (ready, on) = oneshot::channel();
        let (device, id) = (self.clone(), id.clone());
        let task = tokio::spawn(async move {
            let mut ready = Some(ready);
            loop {
                if attached(&id).await {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(());
                    }
                } else {
                    let _ = device.pulse(&mut ready).await;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        let beat = Some(Arc::new(Beat(task)));
        let _ = timeout(Duration::from_secs(4), on).await;
        Device { beat, ..self.clone() }
    }
    pub async fn wake(&self) -> Device {
        let held = self.hold().await;
        if !self.wireless() || held.awake.is_some() {
            return held;
        }
        let device = held.rest();
        let task = tokio::spawn(async move {
            let mut asked = None;
            loop {
                let next = device.stay().await.ok();
                let wait = if next.is_some() { AWAKE / 2 } else { 1 };
                asked = next.or(asked);
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
        });
        Device { awake: Some(Arc::new(Beat(task))), ..held }
    }
    async fn stay(&self) -> Result<Assertion> {
        let line = self.provider()?;
        timeout(Duration::from_secs(8), async {
            let mut agent = Assertion::connect(&line).await?;
            agent.ask(AWAKE).await?;
            Ok(agent)
        })
        .await?
    }
    pub fn at(&self, addr: SocketAddr) -> Device {
        let handle = Some(Handle::Direct(self.id.clone(), addr));
        Device { handle, ..self.rest() }
    }
    pub fn rest(&self) -> Device {
        Device { beat: None, awake: None, ..self.clone() }
    }
    async fn pulse(&self, ready: &mut Option<oneshot::Sender<()>>) -> Result<()> {
        let line = self.provider()?;
        let mut client = timeout(Duration::from_secs(8), HeartbeatClient::connect(&line)).await??;
        let mut wait = 15;
        loop {
            wait = client.get_marco(wait + 5).await?;
            client.send_polo().await?;
            if let Some(ready) = ready.take() {
                let _ = ready.send(());
            }
        }
    }
    pub fn provider(&self) -> Result<Line> {
        Ok(self.handle.as_ref().context("Connect via USB.")?.line())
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

pub type Seen = (String, Option<SocketAddr>);
pub async fn watch(found: mpsc::Sender<Seen>) {
    loop {
        let _ = listen(&found).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
async fn listen(found: &mpsc::Sender<Seen>) -> Result<()> {
    let mut mux = UsbmuxdAddr::default().to_socket().await?;
    let mut ask = plist::Dictionary::new();
    ask.insert("MessageType".into(), "Listen".into());
    ask.insert("ClientVersionString".into(), "Exia Connect".into());
    ask.insert("ProgName".into(), "Exia Connect".into());
    ask.insert("kLibUSBMuxVersion".into(), 3.into());
    let ask: Vec<u8> = RawPacket::new(ask, 1, 8, 1).into();
    mux.write_all(&ask).await?;
    loop {
        let mut head = [0; 16];
        mux.read_exact(&mut head).await?;
        let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]).saturating_sub(16);
        ensure!(size < 1 << 20, "Unexpected device message.");
        let mut body = vec![0; size as usize];
        mux.read_exact(&mut body).await?;
        let message: plist::Dictionary = plist::from_bytes(&body)?;
        if message.get("MessageType").and_then(Value::as_string) == Some("Attached")
            && let Some(seen) = address(&message)
        {
            let _ = found.send(seen).await;
        }
    }
}
async fn attached(id: &str) -> bool {
    let found = async { UsbmuxdConnection::default().await?.get_devices().await };
    matches!(timeout(Duration::from_secs(4), found).await, Ok(Ok(found)) if found.iter().any(|d| d.udid == id))
}
fn address(message: &plist::Dictionary) -> Option<Seen> {
    let about = message.get("Properties")?.as_dictionary()?;
    let id = about.get("SerialNumber")?.as_string()?.to_owned();
    let Some(raw) = about.get("NetworkAddress").and_then(Value::as_data) else {
        return Some((id, None));
    };
    let addr = match raw.len() {
        28.. if raw[..2].contains(&(if cfg!(windows) { 23 } else { 30 })) => {
            let ip: [u8; 16] = raw[8..24].try_into().ok()?;
            let scope = u32::from_ne_bytes(raw[24..28].try_into().ok()?);
            SocketAddrV6::new(ip.into(), LOCKDOWN, 0, scope).into()
        }
        8.. if raw[..2].contains(&2) => {
            let ip: [u8; 4] = raw[4..8].try_into().ok()?;
            SocketAddr::new(ip.into(), LOCKDOWN)
        }
        _ => return Some((id, None)),
    };
    Some((id, Some(addr)))
}

async fn direct(id: String, addr: SocketAddr) -> Option<Device> {
    dial(addr, 1).await.ok()?;
    let found = timeout(Duration::from_secs(6), inspect(Handle::Direct(id, addr)));
    found.await.ok()?.ok()?
}
pub fn pick(addresses: impl Iterator<Item = IpAddr>) -> Option<IpAddr> {
    let all: Vec<IpAddr> = addresses.collect();
    all.iter()
        .find(|a| a.is_ipv4())
        .or_else(|| {
            all.iter()
                .find(|a| matches!(a, IpAddr::V6(v) if !v.is_unicast_link_local()))
        })
        .copied()
}
pub async fn locate(ids: Vec<String>, found: mpsc::Sender<Seen>) {
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else {
        return;
    };
    let search = async {
        let events = daemon.browse("_apple-mobdev2._tcp.local.").ok()?;
        let mut tried = vec![];
        while let Ok(event) = events.recv_async().await {
            let mdns_sd::ServiceEvent::ServiceResolved(s) = event else {
                continue;
            };
            let addr = pick(s.addresses.iter().map(|a| a.to_ip_addr()));
            let Some(addr) = addr.filter(|a| !tried.contains(a)) else {
                continue;
            };
            tried.push(addr);
            let addr = SocketAddr::new(addr, LOCKDOWN);
            for id in &ids {
                if direct(id.clone(), addr).await.is_some() {
                    found.send((id.clone(), Some(addr))).await.ok()?;
                    break;
                }
            }
        }
        Some(())
    };
    let _ = timeout(Duration::from_secs(8), search).await;
    let _ = daemon.shutdown();
}
pub async fn directly(met: Vec<Device>) -> Vec<Device> {
    let mut work = JoinSet::new();
    for d in met {
        if let Some(Handle::Direct(id, addr)) = d.handle {
            work.spawn(direct(id, addr));
        }
    }
    let mut found = vec![];
    while let Some(device) = work.join_next().await {
        found.extend(device.ok().flatten());
    }
    found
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

pub async fn inspect(handle: Handle) -> Result<Option<Device>> {
    let provider = handle.line();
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
    ensure!(id == handle.id(), "The device changed. Reconnect it.");
    Ok(Some(Device {
        id,
        handle: Some(handle),
        beat: None,
        awake: None,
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
    let mut work = JoinSet::new();
    for d in found {
        if matches!(d.connection_type, Connection::Usb | Connection::Network(_)) {
            work.spawn(async move {
                let cable = d.connection_type == Connection::Usb;
                (cable, timeout(Duration::from_secs(6), inspect(Handle::Mux(d))).await)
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
                    beat: None,
                    awake: None,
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
    if let Some(Handle::Direct(id, addr)) = &device.handle
        && let Some(found) = direct(id.clone(), *addr).await
    {
        return Ok(found);
    }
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
