use crate::release::{self, ConnectUpdate};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const LIMIT: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Staged {
    pub version: String,
    program: PathBuf,
}

fn folder() -> Result<PathBuf> {
    let target = crate::setup::target()?;
    Ok(target
        .parent()
        .context("Choose a valid user folder.")?
        .join(".exia-connect-update"))
}

pub fn clean() {
    if let Ok(folder) = folder() {
        let _ = fs::remove_dir_all(folder);
    }
}

fn github(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|h| h == "github.com" || h.ends_with(".githubusercontent.com"))
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && github(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .user_agent(concat!("Exia-Connect/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(900))
        .build()?)
}

async fn expected_digest(client: &reqwest::Client, u: &ConnectUpdate) -> Result<String> {
    let response = client.get(&u.sums).send().await?.error_for_status()?;
    ensure!(
        response.content_length().is_none_or(|n| n <= 64 * 1024),
        "Unexpected checksum list."
    );
    let text = response.text().await?;
    text.lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim().trim_start_matches('*') == u.installer)
        .map(|(hash, _)| hash.to_ascii_lowercase())
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("The update has no checksum.")
}

pub async fn download(u: &ConnectUpdate) -> Result<Staged> {
    ensure!(
        release::newer(&u.version, env!("CARGO_PKG_VERSION")),
        "Connect is up to date."
    );
    let client = client()?;
    let expected = expected_digest(&client, u).await?;
    let root = folder()?;
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root)?;
    let work = tempfile::Builder::new()
        .prefix(&format!("{}-", u.version))
        .tempdir_in(&root)?
        .keep();
    let file = work.join(u.installer);
    let mut out = fs::File::create(&file)?;
    let mut response = client.get(&u.url).send().await?.error_for_status()?;
    ensure!(github(response.url()), "The update came from an unexpected site.");
    let mut digest = Sha256::new();
    let mut n = 0u64;
    while let Some(chunk) = response.chunk().await? {
        n += chunk.len() as u64;
        ensure!(n <= LIMIT, "The update is larger than expected.");
        digest.update(&chunk);
        out.write_all(&chunk)?;
    }
    out.sync_all()?;
    drop(out);
    ensure!(
        release::digest_hex(digest) == expected,
        "The update failed verification."
    );
    let program = prepare(&file, &work, &u.version)?;
    Ok(Staged {
        version: u.version.clone(),
        program,
    })
}

#[cfg(target_os = "macos")]
fn team(path: &Path) -> Option<String> {
    let output = Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=2"])
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stderr);
    text.lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != "not set")
        .map(str::to_owned)
}

#[cfg(target_os = "macos")]
fn prepare(file: &Path, work: &Path, version: &str) -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let running = exe
        .ancestors()
        .nth(3)
        .context("Connect is not running from an app.")?;
    let own = team(running).context("This copy can’t update itself.")?;
    ensure!(
        Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(file)
            .arg(work)
            .status()?
            .success(),
        "Couldn’t open the update."
    );
    let setup = work.join("Install Exia Connect.app");
    let inner = setup.join("Contents/Resources/Install/Exia Connect.app");
    for app in [&setup, &inner] {
        ensure!(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--deep", "--strict"])
                .arg(app)
                .output()?
                .status
                .success(),
            "The update did not pass macOS verification."
        );
        ensure!(
            team(app).as_deref() == Some(own.as_str()),
            "The update is signed by someone else."
        );
    }
    ensure!(
        Command::new("/usr/sbin/spctl")
            .args(["--assess", "--type", "execute"])
            .arg(&setup)
            .output()?
            .status
            .success(),
        "Gatekeeper could not verify the update."
    );
    let info = plist::Value::from_file(inner.join("Contents/Info.plist"))?;
    let string = |key: &str| {
        info.as_dictionary()
            .and_then(|d| d.get(key))
            .and_then(plist::Value::as_string)
            .map(str::to_owned)
    };
    ensure!(
        string("CFBundleIdentifier").as_deref() == Some("com.projectexia.connect")
            && string("CFBundleShortVersionString").as_deref() == Some(version),
        "The update doesn’t match its release."
    );
    Ok(setup.join("Contents/MacOS/Install Exia Connect"))
}

#[cfg(windows)]
fn prepare(file: &Path, _: &Path, _: &str) -> Result<PathBuf> {
    Ok(file.to_path_buf())
}

pub fn launch(s: &Staged, hidden: bool) -> Result<()> {
    if !s.program.is_file() {
        bail!("The downloaded update is missing.");
    }
    let mut command = Command::new(&s.program);
    command.arg("--update").arg(std::process::id().to_string());
    if hidden {
        command.arg("--hidden");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    command.spawn().context("Couldn’t start the update.")?;
    Ok(())
}
