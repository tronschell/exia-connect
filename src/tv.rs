//! Apple TV over the local network without Xcode: Bonjour discovery, code
//! pairing and a userspace tunnel to the TV's install services.
#![cfg_attr(target_os = "macos", allow(dead_code))]

use crate::device::Device;
use anyhow::{Context, Result, bail, ensure};
use idevice::{
    RsdService,
    amfi::AmfiClient,
    installation_proxy::InstallationProxyClient,
    lockdown::LockdownClient,
    misagent::MisagentClient,
    remote_pairing::{
        PeerDevice, RemotePairingClient, RpPairingFile, RpPairingSocket,
        connect_tls_psk_tunnel_native,
    },
    rsd::RsdHandshake,
    tcp::{adapter::Adapter, handle::AdapterHandle},
};
use isideload::util::{keyring_storage::KeyringStorage, storage::SideloadingStorage};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime},
};
use tokio::{net::TcpStream, time::timeout};

const PAIRED: &str = "_remotepairing._tcp.local.";
const PAIRING: &str = "_remotepairing-manual-pairing._tcp.local.";
const AIRPLAY: &str = "_airplay._tcp.local.";
const STORE: &str = "com.projectexia.connect.tv";
const INDEX: &str = "paired";
const HOST: &str = "Exia Connect";

/// How Connect reaches a TV on the network. `pairing` marks a TV that shows
/// its pairing screen and has no saved pairing yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub addr: SocketAddr,
    pub key: String,
    pub pairing: bool,
}

#[derive(Clone)]
struct Advert {
    addr: SocketAddr,
    identifier: String,
    tag: String,
    tv_name: Option<String>,
}
#[derive(Default)]
struct Seen {
    paired: HashMap<String, Advert>,
    pairing: HashMap<String, Advert>,
    // AirPlay names the TV and confirms the model; RemotePairing does neither.
    tvs: HashMap<IpAddr, String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Record {
    key: String,
    public: String,
    private: String,
    identifier: String,
    irk: String,
    udid: String,
    name: String,
    os: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn unhex(text: &str) -> Option<Vec<u8>> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

impl Record {
    fn file(&self) -> Result<RpPairingFile> {
        let data = |v: &str| unhex(v).map(plist::Value::Data).context("Pair this Apple TV again.");
        let mut dict = plist::Dictionary::new();
        dict.insert("public_key".into(), data(&self.public)?);
        dict.insert("private_key".into(), data(&self.private)?);
        dict.insert("identifier".into(), self.identifier.clone().into());
        dict.insert("alt_irk".into(), data(&self.irk)?);
        let mut bytes = vec![];
        plist::Value::Dictionary(dict).to_writer_xml(&mut bytes)?;
        RpPairingFile::from_bytes(&bytes).map_err(|_| anyhow::anyhow!("Pair this Apple TV again."))
    }
    fn matches(&self, advert: &Advert) -> bool {
        unhex(&self.irk).is_some_and(|irk| {
            PeerDevice::validate_auth_tag(&irk, &advert.identifier, &advert.tag)
        })
    }
}

pub fn log(step: &str) {
    use std::io::Write;
    let path = std::env::temp_dir().join("exia-connect-tv.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 512 * 1024) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let _ = writeln!(f, "{}.{:03} {step}", now.as_secs(), now.subsec_millis());
    }
}

fn store() -> KeyringStorage {
    KeyringStorage::new(STORE.into())
}
fn keys() -> Vec<String> {
    store()
        .retrieve(INDEX)
        .ok()
        .flatten()
        .map(|v| v.split(',').filter(|k| !k.is_empty()).map(str::to_owned).collect())
        .unwrap_or_default()
}
fn records() -> Vec<Record> {
    keys()
        .iter()
        .filter_map(|k| store().retrieve_data(k).ok().flatten())
        .filter_map(|v| serde_json::from_slice(&v).ok())
        .collect()
}
fn save(record: &Record) -> Result<()> {
    let s = store();
    s.store_data(&record.key, &serde_json::to_vec(record)?)
        .map_err(|_| anyhow::anyhow!("Unlock your system credential store and try again."))?;
    let mut all = keys();
    if !all.contains(&record.key) {
        all.push(record.key.clone());
        s.store(INDEX, &all.join(","))
            .map_err(|_| anyhow::anyhow!("Unlock your system credential store and try again."))?;
    }
    Ok(())
}

fn seen() -> &'static Mutex<Seen> {
    static SEEN: OnceLock<Mutex<Seen>> = OnceLock::new();
    SEEN.get_or_init(|| {
        let state = Mutex::new(Seen::default());
        if let Ok(daemon) = ServiceDaemon::new() {
            for ty in [PAIRED, PAIRING, AIRPLAY] {
                if let Ok(events) = daemon.browse(ty) {
                    std::thread::Builder::new()
                        .name("bonjour".into())
                        .spawn(move || {
                            while let Ok(event) = events.recv() {
                                observe(ty, event);
                            }
                        })
                        .ok();
                }
            }
            // Browsing lasts as long as Connect runs.
            std::mem::forget(daemon);
        }
        state
    })
}

fn observe(ty: &str, event: ServiceEvent) {
    let mut state = seen().lock().unwrap_or_else(|e| e.into_inner());
    match event {
        ServiceEvent::ServiceResolved(s) => {
            let Some(ip) = crate::device::pick(s.addresses.iter().map(|a| a.to_ip_addr())) else {
                return;
            };
            if ty == AIRPLAY {
                if s.get_property_val_str("model")
                    .is_some_and(|m| m.starts_with("AppleTV"))
                {
                    let name = s
                        .fullname
                        .strip_suffix(&format!(".{AIRPLAY}"))
                        .unwrap_or(&s.fullname)
                        .replace("\\.", ".")
                        .replace("\\\\", "\\");
                    for a in s.addresses.iter() {
                        state.tvs.insert(a.to_ip_addr(), name.clone());
                    }
                }
                return;
            }
            let advert = Advert {
                addr: SocketAddr::new(ip, s.port),
                identifier: s
                    .get_property_val_str("identifier")
                    .unwrap_or_default()
                    .to_owned(),
                tag: s
                    .get_property_val_str("authTag")
                    .unwrap_or_default()
                    .to_owned(),
                // The pairing screen's own record names the TV on recent tvOS.
                tv_name: s
                    .get_property_val_str("model")
                    .filter(|m| m.starts_with("AppleTV"))
                    .and(s.get_property_val_str("name"))
                    .map(str::to_owned),
            };
            if ty == PAIRED {
                state.paired.insert(s.fullname.clone(), advert);
            } else {
                state.pairing.insert(s.fullname.clone(), advert);
            }
        }
        ServiceEvent::ServiceRemoved(_, name) => {
            state.paired.remove(&name);
            state.pairing.remove(&name);
        }
        _ => (),
    }
}

/// Paired TVs that answer on the network, and TVs showing their pairing screen.
pub fn list() -> Vec<Device> {
    let (paired, pairing, tvs) = {
        let state = seen().lock().unwrap_or_else(|e| e.into_inner());
        (
            state.paired.values().cloned().collect::<Vec<_>>(),
            state.pairing.values().cloned().collect::<Vec<_>>(),
            state.tvs.clone(),
        )
    };
    let saved = records();
    let mut devices: Vec<Device> = vec![];
    for advert in &paired {
        if let Some(r) = saved.iter().find(|r| r.matches(advert)) {
            if r.udid.is_empty() {
                enrich_later(r.clone(), advert.addr);
                continue;
            }
            devices.push(Device {
                id: r.udid.clone(),
                handle: None,
                beat: None,
                awake: None,
                name: r.name.clone(),
                os: r.os.clone(),
                ipad: false,
                tv: true,
                link: Some(Link {
                    addr: advert.addr,
                    key: r.key.clone(),
                    pairing: false,
                }),
            });
        }
    }
    for advert in &pairing {
        let ip = advert.addr.ip();
        let Some(name) = advert.tv_name.as_ref().or(tvs.get(&ip)) else {
            continue;
        };
        if devices.iter().any(|d| d.link.as_ref().is_some_and(|l| l.addr.ip() == ip)) {
            continue;
        }
        devices.push(Device {
            id: format!("pair-{}", advert.identifier),
            handle: None,
            beat: None,
            awake: None,
            name: name.clone(),
            os: String::new(),
            ipad: false,
            tv: true,
            link: Some(Link {
                addr: advert.addr,
                key: advert.identifier.clone(),
                pairing: true,
            }),
        });
    }
    devices
}

struct Tunnel {
    handle: AdapterHandle,
    rsd: RsdHandshake,
}

async fn open(addr: SocketAddr, file: &mut RpPairingFile) -> Result<Tunnel> {
    timeout(Duration::from_secs(20), async {
        log(&format!("tunnel: connecting {addr}"));
        let socket = TcpStream::connect(addr).await?;
        let mut client = RemotePairingClient::new(RpPairingSocket::new(socket), HOST);
        client
            .connect(file, async || String::new())
            .await
            .map_err(|e| {
                log(&format!("tunnel: verify failed {e:?}"));
                anyhow::anyhow!("This Apple TV no longer accepts Connect. Pair it again.")
            })?;
        log("tunnel: verified");
        let port = client.create_tcp_listener().await?;
        log(&format!("tunnel: listener {port}"));
        let stream = TcpStream::connect(SocketAddr::new(addr.ip(), port)).await?;
        let tunnel = connect_tls_psk_tunnel_native(stream, client.encryption_key()).await?;
        let info = tunnel.info.clone();
        let mut adapter = Adapter::new(
            Box::new(tunnel.into_inner()),
            info.client_address.parse()?,
            info.server_address.parse()?,
        );
        adapter.set_mss((info.mtu as usize).clamp(1280, 8192) - 60);
        let mut handle = adapter.to_async_handle();
        log(&format!("tunnel: up {info:?}"));
        let rsd = RsdHandshake::new(handle.connect(info.server_rsd_port).await?).await?;
        log(&format!("tunnel: rsd {} services", rsd.services.len()));
        anyhow::Ok(Tunnel { handle, rsd })
    })
    .await
    .context("Your Apple TV didn’t answer. Wake it and keep it on the same network.")?
}

fn tunnels() -> &'static tokio::sync::Mutex<HashMap<String, Tunnel>> {
    static TUNNELS: OnceLock<tokio::sync::Mutex<HashMap<String, Tunnel>>> = OnceLock::new();
    TUNNELS.get_or_init(Default::default)
}

async fn connect<S: RsdService>(device: &Device) -> Result<S> {
    let link = device.link.as_ref().context("Pair your Apple TV first.")?;
    ensure!(!link.pairing, "Pair your Apple TV first.");
    let mut cache = tunnels().lock().await;
    for fresh in [false, true] {
        if fresh || !cache.contains_key(&link.key) {
            let record = records()
                .into_iter()
                .find(|r| r.key == link.key)
                .context("Pair your Apple TV again.")?;
            cache.remove(&link.key);
            let tunnel = open(link.addr, &mut record.file()?).await?;
            // The TV may have updated tvOS since it was paired.
            if let Some((udid, os)) = described(&tunnel)
                && udid == record.udid
                && os != record.os
            {
                let _ = save(&Record { os, ..record });
            }
            cache.insert(link.key.clone(), tunnel);
        }
        let t = cache.get_mut(&link.key).context("Pair your Apple TV again.")?;
        if let Ok(Ok(service)) =
            timeout(Duration::from_secs(10), S::connect_rsd(&mut t.handle, &mut t.rsd)).await
        {
            return Ok(service);
        }
    }
    cache.remove(&link.key);
    bail!("Your Apple TV didn’t answer. Wake it and keep it on the same network.")
}

/// Closes the tunnel, so the TV is free to sleep.
pub async fn leave(device: &Device) {
    if let Some(link) = &device.link
        && tunnels().lock().await.remove(&link.key).is_some()
    {
        log("tunnel: closed");
    }
}

pub async fn installed(device: &Device, bundle: &str) -> Result<Option<(String, String)>> {
    let mut proxy: InstallationProxyClient = connect(device).await?;
    let apps = timeout(
        Duration::from_secs(12),
        proxy.get_apps(Some("User"), Some(vec![bundle.to_owned()])),
    )
    .await
    .context("Wake your Apple TV to check Exia.")??;
    let Some(app) = apps.get(bundle) else {
        return Ok(None);
    };
    let key = |name: &str| {
        app.as_dictionary()
            .and_then(|v| v.get(name))
            .and_then(plist::Value::as_string)
            .map(str::to_owned)
            .context("Could not confirm the installed build.")
    };
    Ok(Some((key("CFBundleShortVersionString")?, key("CFBundleVersion")?)))
}

pub async fn found(device: &Device) -> Result<Option<(String, (String, String))>> {
    let mut proxy: InstallationProxyClient = connect(device).await?;
    timeout(Duration::from_secs(12), crate::device::browse(&mut proxy))
        .await
        .context("Wake your Apple TV to check Exia.")?
}

pub async fn expires(device: &Device, bundle: &str) -> Result<Option<SystemTime>> {
    let mut agent: MisagentClient = connect(device).await?;
    let profiles = timeout(Duration::from_secs(12), agent.copy_all())
        .await
        .context("Wake your Apple TV to check Exia.")??;
    Ok(crate::device::latest_profile(&profiles, bundle))
}

pub async fn transfer(device: &Device, app: &Path) -> Result<()> {
    let link = device.link.as_ref().context("Pair your Apple TV first.")?;
    // Validate the tunnel first so a stale one never fails an install halfway.
    drop(connect::<InstallationProxyClient>(device).await?);
    let mut cache = tunnels().lock().await;
    let t = cache.get_mut(&link.key).context("Pair your Apple TV again.")?;
    let result = timeout(
        Duration::from_secs(600),
        idevice::utils::installation::install_package_rsd(&mut t.handle, &mut t.rsd, app, None),
    )
    .await;
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => {
            cache.remove(&link.key);
            bail!("Installation failed. Keep your Apple TV awake, check Developer Mode, then retry.")
        }
        Err(_) => {
            cache.remove(&link.key);
            bail!("Transfer timed out. Check the Apple TV before retrying.")
        }
    }
}

/// Pairs with a TV that shows its pairing screen, using the code it displays.
pub async fn pair<F>(device: &Device, code: impl Fn() -> F) -> Result<()>
where
    F: Future<Output = String>,
{
    let link = device.link.as_ref().context("Open the pairing screen on your Apple TV.")?;
    ensure!(link.pairing, "This Apple TV is already paired.");
    let socket = timeout(Duration::from_secs(10), TcpStream::connect(link.addr))
        .await
        .context("Your Apple TV didn’t answer. Keep it on the same network.")??;
    let mut file = RpPairingFile::generate(HOST);
    let mut client = RemotePairingClient::new(RpPairingSocket::new(socket), HOST);
    log(&format!("pair: connected {}", link.addr));
    timeout(Duration::from_secs(300), client.connect(&mut file, code))
        .await
        .context("Pairing timed out. Open the pairing screen on your Apple TV and try again.")?
        .map_err(|e| {
            log(&format!("pair: failed {e:?}"));
            anyhow::anyhow!("Pairing didn’t finish. Check the code on your TV and try again.")
        })?;
    let irk = file
        .alt_irk()
        .context("Pairing didn’t finish. Try again.")?
        .to_vec();
    let peer = client.paired_peer_device().ok().cloned();
    drop(client);
    log("pair: paired");
    let record = Record {
        key: peer
            .as_ref()
            .map(|p| p.account_id.clone())
            .unwrap_or_else(|| link.key.clone()),
        public: hex(&file.public_key_bytes()),
        private: hex(&file.private_key_bytes()),
        identifier: file.identifier().to_owned(),
        irk: hex(&irk),
        udid: String::new(),
        name: peer
            .as_ref()
            .map(|p| p.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| device.name.clone()),
        os: String::new(),
    };
    // Keep the pairing even if the TV goes quiet before Connect reads its details.
    save(&record)?;
    // tvOS serves tunnels only on its regular service, not on the pairing screen's.
    let mut addr = None;
    for _ in 0..20 {
        addr = seen()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .paired
            .values()
            .find(|a| record.matches(a) || a.addr.ip() == link.addr.ip())
            .map(|a| a.addr);
        if addr.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    enrich(record, addr.unwrap_or(SocketAddr::new(link.addr.ip(), 49152))).await
}

fn described(t: &Tunnel) -> Option<(String, String)> {
    let prop = |k: &str| {
        t.rsd
            .properties
            .get(k)
            .and_then(plist::Value::as_string)
            .map(str::to_owned)
    };
    Some((
        prop("UniqueDeviceID")?,
        prop("OSVersion").or(prop("ProductVersion"))?,
    ))
}

async fn details(t: &mut Tunnel) -> Result<(String, String)> {
    if let Some(found) = described(t) {
        return Ok(found);
    }
    let mut lockdown = timeout(
        Duration::from_secs(10),
        LockdownClient::connect_rsd(&mut t.handle, &mut t.rsd),
    )
    .await
    .context("Your Apple TV didn’t answer. Try again.")??;
    let mut read = async |key: &str| -> Result<String> {
        timeout(Duration::from_secs(10), lockdown.get_value(Some(key), None))
            .await
            .context("Your Apple TV didn’t answer. Try again.")??
            .as_string()
            .map(str::to_owned)
            .context("Missing device information.")
    };
    Ok((read("UniqueDeviceID").await?, read("ProductVersion").await?))
}

async fn enrich(mut record: Record, addr: SocketAddr) -> Result<()> {
    log(&format!("enrich: {addr}"));
    let mut tunnel = open(addr, &mut record.file()?).await?;
    let (udid, os) = details(&mut tunnel).await?;
    log(&format!("enrich: os {os}"));
    // Lets a TV that never met Xcode show Developer Mode in Settings.
    if let Ok(Ok(mut amfi)) = timeout(
        Duration::from_secs(5),
        AmfiClient::connect_rsd(&mut tunnel.handle, &mut tunnel.rsd),
    )
    .await
    {
        let _ = timeout(
            Duration::from_secs(5),
            amfi.reveal_developer_mode_option_in_ui(),
        )
        .await;
    }
    record.udid = udid;
    record.os = os;
    save(&record)?;
    tunnels().lock().await.insert(record.key.clone(), tunnel);
    log("enrich: saved");
    Ok(())
}

fn enrich_later(record: Record, addr: SocketAddr) {
    static BUSY: Mutex<Vec<String>> = Mutex::new(vec![]);
    static TRIED: Mutex<Option<SystemTime>> = Mutex::new(None);
    let wait = Duration::from_secs(if crate::service::is_open() { 60 } else { 6 * 3600 });
    let mut tried = TRIED.lock().unwrap_or_else(|e| e.into_inner());
    if tried.is_some_and(|t| crate::service::since(t) < wait) {
        return;
    }
    *tried = Some(SystemTime::now());
    let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    if busy.contains(&record.key) {
        return;
    }
    busy.push(record.key.clone());
    let key = record.key.clone();
    tokio::spawn(async move {
        if let Err(e) = enrich(record, addr).await {
            log(&format!("enrich: failed {e}"));
        }
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).retain(|k| *k != key);
    });
}

/// Starts Bonjour browsing early so TVs show up on the first scan.
pub fn start() {
    let _ = seen();
}
