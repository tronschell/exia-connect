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
            Self::Tv => "tvos",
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

fn version(value: &str) -> Result<[u32; 3]> {
    let mut parts = [0; 3];
    for (i, component) in value.split('.').enumerate() {
        ensure!(
            i < 3 && component.bytes().all(|b| b.is_ascii_digit()),
            "Unknown version format."
        );
        parts[i] = component.parse().context("Unknown version number.")?;
    }
    Ok(parts)
}

impl Release {
    pub fn label(&self) -> String {
        format!("{} ({})", self.version, self.build)
    }
    pub fn compare(&self, v: &str, b: &str) -> Result<Ordering> {
        Ok((version(&self.version)?, self.build.parse::<u64>()?)
            .cmp(&(version(v)?, b.parse::<u64>()?)))
    }
    pub fn supports(&self, os: &str) -> bool {
        matches!((version(os),version(&self.min_os)),(Ok(device),Ok(min)) if device>=min)
    }
    pub fn check(&self, platform: Platform) -> Result<()> {
        ensure!(self.platform == platform, "Wrong Exia platform.");
        let mac = platform == Platform::Mac;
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
        let platform = platform.name();
        let ext = if mac { "dmg" } else { "ipa" };
        ensure!(
            self.url == format!("{HOST}/{platform}/Exia-{}.{ext}", self.version),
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
            n == self.size
                && digest
                    .finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
                    == self.sha256,
            "Exia’s file failed verification. Nothing was installed."
        );
        dest.sync_all()?;
        Ok(())
    }
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(300))
        .build()?)
}
async fn feed(name: &str) -> Result<Vec<u8>> {
    let mut response = client()?
        .get(format!("{HOST}/{name}/latest.json"))
        .timeout(Duration::from_secs(18))
        .send()
        .await?
        .error_for_status()?;
    ensure!(response.status() == 200, "Release feed unavailable.");
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() + buf.len() <= 64 * 1024,
            "Unexpected release response."
        );
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}
pub async fn connect_update() -> Result<Option<(String, String)>> {
    #[derive(Deserialize)]
    struct ConnectRelease {
        version: String,
        platforms: Vec<String>,
    }
    let record: ConnectRelease = serde_json::from_slice(&feed("connect").await?)?;
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "macOS-arm64",
        ("macos", "x86_64") => "macOS-x86_64",
        ("windows", "x86_64") => "Windows-x64",
        _ => return Ok(None),
    };
    if version(&record.version)? <= version(env!("CARGO_PKG_VERSION"))?
        || !record.platforms.iter().any(|s| s == platform)
    {
        return Ok(None);
    }
    let url = format!(
        "{HOST}/connect/{}/Exia-Connect-{platform}.zip",
        record.version
    );
    Ok(Some((record.version, url)))
}
pub async fn latest(platform: Platform) -> Result<Release> {
    let mut r: Release = serde_json::from_slice(&feed(platform.name()).await?)?;
    r.platform = platform;
    r.check(platform)?;
    Ok(r)
}

pub struct Package {
    _temp: TempDir,
    pub bundle: PathBuf,
}
pub async fn prepare(r: &Release, progress: impl Fn(Transfer)) -> Result<Package> {
    ensure!(r.platform != Platform::Mac, "Expected a device IPA.");
    r.check(r.platform)?;
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("Exia.ipa");
    r.fetch(&mut File::create(&file)?, progress).await?;
    let bundle = temp.path().join("Payload/Exia.app");
    let mut archive = zip::ZipArchive::new(File::open(file)?)?;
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
    let path = folder.join(format!("Exia-{}.dmg", r.version));
    // Reveal a previously verified download without overwriting a user's file.
    if let Ok(meta) = fs::symlink_metadata(&path)
        && meta.is_file()
        && meta.len() == r.size
    {
        let mut f = File::open(&path)?;
        let mut digest = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let count = f.read(&mut buf)?;
            if count == 0 {
                break;
            }
            digest.update(&buf[..count]);
        }
        if digest
            .finalize()
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>()
            == r.sha256
        {
            return Ok(path);
        }
    }
    temp.persist_noclobber(&path)
        .context("Can’t save this file. Check Downloads for an existing copy.")?;
    Ok(path)
}
