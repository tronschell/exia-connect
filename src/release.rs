use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
#[cfg(target_os = "macos")]
use std::{fs, io::Read};
use tempfile::TempDir;

const HOST: &str = "https://dl.projectexia.com";
pub const BASE: &str = "com.projectexia.app";
const LIMIT: u64 = 768 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, Default)]
pub enum Platform {
    #[default]
    Ios,
    Tv,
    Mac,
}
impl Platform {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Tv => "tv",
            Self::Mac => "mac",
        }
    }
}
#[derive(Clone, Copy)]
pub struct Transfer {
    pub received: u64,
    pub total: u64,
    pub bytes_sec: f64,
}
impl Transfer {
    pub fn percent(self) -> u64 {
        self.received * 100 / self.total
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Release {
    #[serde(default)]
    pub platform: Platform,
    pub version: String,
    pub build: String,
    #[serde(alias = "bytes")]
    pub size: u64,
    pub sha256: String,
    #[serde(rename = "minOS")]
    pub min_os: String,
    #[serde(default)]
    pub url: String,
}

pub fn order(a: &(String, String), b: &(String, String)) -> Result<Ordering> {
    Ok((version(&a.0)?, a.1.parse::<u64>()?).cmp(&(version(&b.0)?, b.1.parse::<u64>()?)))
}

fn version(value: &str) -> Result<[u32; 4]> {
    let mut parts = [0; 4];
    for (i, component) in value.split('.').enumerate() {
        ensure!(
            i < 4 && component.bytes().all(|b| b.is_ascii_digit()),
            "Unknown version format."
        );
        parts[i] = component.parse().context("Unknown version number.")?;
    }
    Ok(parts)
}

impl Release {
    pub fn compare(&self, v: &str, b: &str) -> Result<Ordering> {
        Ok((version(&self.version)?, self.build.parse::<u64>()?)
            .cmp(&(version(v)?, b.parse::<u64>()?)))
    }
    pub fn supports(&self, os: &str) -> bool {
        matches!((version(os),version(&self.min_os)),(Ok(device),Ok(min)) if device>=min)
    }
    pub fn check(&self, platform: Platform) -> Result<()> {
        ensure!(self.platform == platform, "Wrong Exia platform.");
        version(&self.version)?;
        version(&self.min_os)?;
        ensure!(
            self.size > 0
                && self.size <= LIMIT
                && self.build.parse::<u64>()? > 0
                && self.sha256.len() == 64
                && self.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "Incomplete release information."
        );
        let filename = match platform {
            Platform::Ios => format!("Exia-{}.ipa", self.version),
            Platform::Tv => format!("Exia-tvOS-{}.ipa", self.version),
            Platform::Mac => format!("Exia-{}.dmg", self.version),
        };
        ensure!(
            self.url == format!("{HOST}/{}/{filename}", platform.name()),
            "This release is outside the Exia download site."
        );
        Ok(())
    }
    pub async fn fetch(&self, dest: &mut File, progress: impl Fn(Transfer)) -> Result<()> {
        let mut digest = Sha256::new();
        let mut n = 0;
        let mut last = Instant::now();
        let mut base = 0;
        let mut reported = last;
        progress(Transfer {
            received: 0,
            total: self.size,
            bytes_sec: 0.,
        });
        let mut accept = |chunk: &[u8]| -> Result<()> {
            n += chunk.len() as u64;
            ensure!(n <= self.size, "Download larger than the release record.");
            digest.update(chunk);
            dest.write_all(chunk)?;
            let elapsed = last.elapsed();
            if reported.elapsed() >= Duration::from_millis(250) || n == self.size {
                reported = Instant::now();
                let rate = (n - base) as f64 / elapsed.as_secs_f64().max(0.001);
                progress(Transfer {
                    received: n,
                    total: self.size,
                    bytes_sec: rate,
                });
                if elapsed >= Duration::from_secs(1) {
                    base = n;
                    last = Instant::now();
                }
            }
            Ok(())
        };
        let mut response = client()?.get(&self.url).send().await?.error_for_status()?;
        ensure!(response.status() == 200, "Invalid download response.");
        while let Some(data) = response.chunk().await? {
            accept(&data)?;
        }
        ensure!(
            n == self.size && digest_hex(digest) == self.sha256,
            "Exia’s file failed verification. Nothing was installed."
        );
        dest.sync_all()?;
        Ok(())
    }
}

pub fn digest_hex(digest: Sha256) -> String {
    digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(12))
        .read_timeout(Duration::from_secs(30))
        .build()?)
}
async fn feed(url: &str, limit: usize) -> Result<Option<Vec<u8>>> {
    let mut response = client()?
        .get(url)
        .header(
            reqwest::header::USER_AGENT,
            concat!("Exia-Connect/", env!("CARGO_PKG_VERSION")),
        )
        .timeout(Duration::from_secs(18))
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    ensure!(response.status() == 200, "Release feed unavailable.");
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() + buf.len() <= limit,
            "Unexpected release response."
        );
        buf.extend_from_slice(&chunk);
    }
    Ok(Some(buf))
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConnectUpdate {
    pub version: String,
    pub installer: &'static str,
    pub url: String,
    pub sums: String,
}
pub fn connect_installer() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("Exia-Connect-macOS-arm64.zip"),
        ("windows", "x86_64") => Some("Exia-Connect-Windows-x64.exe"),
        _ => None,
    }
}
pub fn newer(candidate: &str, current: &str) -> bool {
    matches!((version(candidate), version(current)), (Ok(a), Ok(b)) if a > b)
}

pub async fn connect_update() -> Result<Option<ConnectUpdate>> {
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        state: String,
        size: u64,
    }
    #[derive(Deserialize)]
    struct ConnectRelease {
        tag_name: String,
        assets: Vec<Asset>,
        draft: bool,
    }
    let Some(installer) = connect_installer() else {
        return Ok(None);
    };
    let Some(bytes) = feed(
        "https://api.github.com/repos/tronschell/exia-connect/releases?per_page=10",
        1024 * 1024,
    )
    .await?
    else {
        return Ok(None);
    };
    let records: Vec<ConnectRelease> = serde_json::from_slice(&bytes)?;
    let ready = |r: &ConnectRelease, name: &str| {
        r.assets
            .iter()
            .any(|a| a.name == name && a.state == "uploaded" && a.size > 0)
    };
    // Preview releases count: every Connect build so far is a preview.
    let Some(tag) = records
        .iter()
        .filter(|r| !r.draft && ready(r, installer) && ready(r, "SHA256SUMS.txt"))
        .filter_map(|r| r.tag_name.strip_prefix('v'))
        .filter(|tag| version(tag).is_ok())
        .max_by_key(|tag| version(tag).unwrap_or_default())
    else {
        return Ok(None);
    };
    if !newer(tag, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    // Construct only the expected repository URLs. Never follow a URL supplied by a feed.
    let base = format!("https://github.com/tronschell/exia-connect/releases/download/v{tag}");
    Ok(Some(ConnectUpdate {
        version: tag.into(),
        installer,
        url: format!("{base}/{installer}"),
        sums: format!("{base}/SHA256SUMS.txt"),
    }))
}

pub async fn latest(platform: Platform) -> Result<Option<Release>> {
    let url = format!("{HOST}/{}/latest.json", platform.name());
    let Some(bytes) = feed(&url, 64 * 1024).await? else {
        return Ok(None);
    };
    let mut r: Release = serde_json::from_slice(&bytes)?;
    r.platform = platform;
    r.check(platform)?;
    Ok(Some(r))
}

const TEMP: &str = "exia-connect-";
pub fn clean() {
    for item in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let old = item
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|t| t.as_secs() > 86400));
        if old && item.file_name().to_str().is_some_and(|n| n.starts_with(TEMP)) {
            let _ = std::fs::remove_dir_all(item.path());
        }
    }
}
pub struct Package {
    _temp: TempDir,
    pub bundle: PathBuf,
}
pub async fn prepare(r: &Release, progress: impl Fn(Transfer)) -> Result<Package> {
    ensure!(r.platform != Platform::Mac, "Expected a device IPA.");
    r.check(r.platform)?;
    let temp = tempfile::Builder::new().prefix(TEMP).tempdir()?;
    let file = temp.path().join("Exia.ipa");
    r.fetch(&mut File::create(&file)?, progress).await?;
    let bundle = temp.path().join("Payload/Exia.app");
    let mut archive = zip::ZipArchive::new(File::open(&file)?)?;
    let mut remaining = 2_000_000_000u64;
    for i in 0..archive.len() {
        let item = archive.by_index(i)?;
        let path = item.enclosed_name().context("Invalid IPA path.")?;
        if !(path == Path::new("Payload") || path.starts_with("Payload/Exia.app"))
            || item.is_symlink()
        {
            bail!("Unexpected content in the Exia package.");
        }
        remaining = remaining
            .checked_sub(item.size())
            .context("Package too large.")?;
    }
    archive.extract(temp.path())?;
    drop(archive);
    std::fs::remove_file(file)?;
    let info = plist::Value::from_file(bundle.join("Info.plist"))?;
    let string = |key: &str| info.as_dictionary()?.get(key)?.as_string();
    let tv = r.platform == Platform::Tv;
    ensure!(
        string("DTPlatformName") == Some(if tv { "appletvos" } else { "iphoneos" })
            && info
                .as_dictionary()
                .and_then(|d| d.get("UIDeviceFamily"))
                .and_then(plist::Value::as_array)
                .is_some_and(|ids| ids
                    .iter()
                    .any(|id| id.as_unsigned_integer() == Some(if tv { 3 } else { 1 }))),
        "The IPA was built for a different device family."
    );
    ensure!(
        string("CFBundleIdentifier") == Some(BASE)
            && string("CFBundleShortVersionString") == Some(&r.version)
            && string("CFBundleVersion") == Some(&r.build)
            && string("MinimumOSVersion") == Some(&r.min_os),
        "The Exia app doesn’t match its release record."
    );
    Ok(Package {
        _temp: temp,
        bundle,
    })
}

#[cfg(target_os = "macos")]
pub async fn save_mac(r: &Release, progress: impl Fn(Transfer)) -> Result<PathBuf> {
    use std::process::Command;
    r.check(Platform::Mac)?;
    let folder = std::env::home_dir()
        .context("Home directory unavailable.")?
        .join("Downloads");
    let mut temp = tempfile::Builder::new()
        .suffix(".dmg")
        .tempfile_in(&folder)?;
    r.fetch(temp.as_file_mut(), progress).await?;
    let status = Command::new("/usr/sbin/spctl")
        .args([
            "--assess",
            "--type",
            "open",
            "--context",
            "context:primary-signature",
        ])
        .arg(temp.path())
        .output()?;
    ensure!(
        status.status.success(),
        "Gatekeeper could not verify this Mac installer."
    );
    // An earlier build can have the same marketing version. Keep it intact and
    // use the build number when the plain filename is already taken.
    for filename in [
        format!("Exia-{}.dmg", r.version),
        format!("Exia-{} ({}).dmg", r.version, r.build),
    ] {
        let path = folder.join(filename);
        match temp.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => temp = e.file,
            Err(e) => return Err(e.error).context("Can’t save Exia to Downloads."),
        }
        if let Ok(meta) = fs::symlink_metadata(&path)
            && meta.is_file()
            && meta.len() == r.size
            && let Ok(mut f) = File::open(&path)
        {
            let mut digest = Sha256::new();
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                let count = f.read(&mut buf)?;
                if count == 0 {
                    break;
                }
                digest.update(&buf[..count]);
            }
            if digest_hex(digest) == r.sha256 {
                return Ok(path);
            }
        }
    }
    bail!("Move the older Exia installers out of Downloads, then try again.")
}
