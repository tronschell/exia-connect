use anyhow::{Context as _, Result, bail, ensure};
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, Icon,
        button::{Button, ButtonVariants},
    },
    prelude::*,
    *,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

pub fn requested() -> bool {
    // One program: the downloaded copy installs itself, the installed copy runs Connect.
    #[cfg(windows)]
    {
        update_request().is_some() || !running_installed()
    }
    #[cfg(target_os = "macos")]
    {
        std::env::current_exe()
            .is_ok_and(|exe| exe.file_name().is_some_and(|n| n == "Install Exia Connect"))
    }
}
pub fn target() -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    let path = std::env::home_dir()
        .context("Home directory unavailable.")?
        .join("Applications/Exia Connect.app");
    #[cfg(windows)]
    let path = PathBuf::from(
        std::env::var_os("LOCALAPPDATA").context("Windows user directory unavailable.")?,
    )
    .join("Programs")
    .join("Exia Connect");
    Ok(path)
}
pub fn binary(path: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    return path.join("Contents/MacOS/Exia Connect");
    #[cfg(windows)]
    return path.join("Exia Connect.exe");
}

fn receipt(location: &Path) -> Option<PathBuf> {
    Some(location.parent()?.join(".exia-connect-installed"))
}
// Only the installed copy replaces itself. macOS can run it from a translocated
// path, so compare contents with the receipt instead of comparing paths.
pub fn running_managed() -> bool {
    let Ok(location) = target() else {
        return false;
    };
    let Some(recorded) = receipt(&location).and_then(|r| fs::read_to_string(r).ok()) else {
        return false;
    };
    std::env::current_exe().is_ok_and(|exe| checksum(&exe).is_ok_and(|c| c == recorded))
        && checksum(&binary(&location)).is_ok_and(|c| c == recorded)
}

pub struct UpdateRequest {
    pid: u32,
    hidden: bool,
}
pub fn update_request() -> Option<UpdateRequest> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let at = args.iter().position(|a| a == "--update")?;
    Some(UpdateRequest {
        pid: args.get(at + 1)?.parse().ok()?,
        hidden: args.iter().any(|a| a == "--hidden"),
    })
}
pub fn apply_update(request: &UpdateRequest) -> Result<()> {
    ensure!(
        crate::tray::wait_exit(request.pid, 60_000),
        "Quit Exia Connect, then try again."
    );
    let mut tries = 0;
    let dest = loop {
        match install() {
            Ok(dest) => break dest,
            Err(_) if tries < 5 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            Err(e) => return Err(e),
        }
    };
    open(&dest, request.hidden)
}

fn checksum(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|v| format!("{v:02x}")).collect())
}
#[cfg(target_os = "macos")]
fn stage(folder: &Path) -> Result<()> {
    let exe = std::env::current_exe()?;
    let install = exe
        .parent()
        .and_then(Path::parent)
        .context("Open the complete installer app.")?
        .join("Resources/Install/Exia Connect.app");
    ensure!(
        install.is_dir(),
        "Missing app. Download the complete installer again."
    );
    ensure!(
        Command::new("/usr/bin/ditto")
            .arg(&install)
            .arg(folder)
            .status()?
            .success(),
        "Can’t copy the app. Check free space and your Applications folder."
    );
    ensure!(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(folder)
            .output()?
            .status
            .success(),
        "The app did not pass macOS verification. Download a fresh copy."
    );
    let info = plist::Value::from_file(folder.join("Contents/Info.plist"))?;
    ensure!(
        info.as_dictionary()
            .and_then(|d| d.get("CFBundleIdentifier"))
            .and_then(plist::Value::as_string)
            == Some("com.projectexia.connect"),
        "Wrong app in the installer."
    );
    Ok(())
}
#[cfg(windows)]
fn running_installed() -> bool {
    let same = |a: &Path, b: &Path| match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy()),
        _ => false,
    };
    match (std::env::current_exe(), target()) {
        (Ok(exe), Ok(location)) => same(&exe, &binary(&location)),
        _ => false,
    }
}
#[cfg(windows)]
fn stage(folder: &Path) -> Result<()> {
    const NOTICES: [(&str, &[u8]); 3] = [
        ("LICENSE", include_bytes!("../LICENSE")),
        ("LGPL-2.1.txt", include_bytes!("../licenses/LGPL-2.1.txt")),
        ("NOTICES.md", include_bytes!("../licenses/NOTICES.md")),
    ];
    let fail = "Check free space and app folder permissions.";
    fs::create_dir_all(folder).context(fail)?;
    fs::copy(std::env::current_exe()?, binary(folder)).context(fail)?;
    for (name, text) in NOTICES {
        fs::write(folder.join(name), text).context(fail)?;
    }
    Ok(())
}
#[cfg(windows)]
fn start_link(exe: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    unsafe extern "C" {
        fn connect_start_link(path: *const u16) -> i32;
    }
    let name: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe { connect_start_link(name.as_ptr()) != 0 }
}
fn install() -> Result<PathBuf> {
    let location = target()?;
    let parent = location.parent().context("Choose a valid user folder.")?;
    fs::create_dir_all(parent).context("Can’t write to your Applications folder.")?;
    let _guard = crate::install_lock::acquire(
        &parent.join(".exia-connect-install.lock"),
        "Another installation is in progress.",
    )?;
    let staging = tempfile::Builder::new()
        .prefix(".exia-")
        .tempdir_in(parent)
        .context("Check free space and permissions.")?;
    let fresh = staging.path().join(location.file_name().unwrap());
    stage(&fresh)?;
    let digest = checksum(&binary(&fresh)).context("Incomplete installer. Download it again.")?;
    let receipt = receipt(&location).context("Choose a valid user folder.")?;
    let previous = parent.join(".exia-connect-previous");
    // Prepare the receipt before moving anything. A full disk or an
    // unwritable directory must leave the current installation usable.
    let mut record = tempfile::NamedTempFile::new_in(parent)?;
    std::io::Write::write_all(&mut record, digest.as_bytes())?;
    record.as_file().sync_all()?;
    let replacing = location.try_exists()?;
    if replacing {
        ensure!(
            !location.is_symlink() && location.is_dir(),
            "Choose a different location for the existing item."
        );
        let prior = checksum(&binary(&location))
            .context("Another item is using this name. Move it before installing.")?;
        ensure!(
            fs::read_to_string(&receipt).ok().as_ref() == Some(&prior),
            "An unmanaged copy exists. Move it before installing."
        );
        if prior == digest {
            #[cfg(target_os = "macos")]
            ensure!(
                Command::new("/usr/bin/codesign")
                    .args(["--verify", "--deep", "--strict"])
                    .arg(&location)
                    .output()?
                    .status
                    .success(),
                "The installed copy has changed. Move it and reinstall."
            );
            #[cfg(windows)]
            if !start_link(&binary(&location)) {
                bail!("Installed. Open Exia Connect from your local Programs folder.")
            }
            return Ok(location);
        }
        // The installed copy matches its receipt, so a leftover from an interrupted
        // update is no longer needed and must not block every later one.
        if previous.try_exists()? {
            fs::remove_dir_all(&previous)
                .context("Move .exia-connect-previous out of your app folder and retry.")?;
        }
        fs::rename(&location, &previous).context("Quit Exia Connect and retry.")?;
    }
    if let Err(e) = fs::rename(&fresh, &location) {
        if replacing && fs::rename(&previous, &location).is_err() {
            bail!("Previous copy preserved in .exia-connect-previous. Restore it before retrying.")
        }
        return Err(e).context("Can’t move the app into place. Check permissions.");
    }
    if record.persist(&receipt).is_err() {
        if fs::rename(&location, &fresh).is_err() {
            bail!("Couldn’t save the install receipt. Close Connect and check your app folder.")
        }
        if replacing && fs::rename(&previous, &location).is_err() {
            bail!("Previous copy preserved in .exia-connect-previous. Restore it before retrying.")
        }
        bail!("Couldn’t save the install receipt. Check permissions and free space, then retry.")
    }
    if replacing {
        // Leave the previous copy intact until the new version is committed.
        fs::rename(&previous, staging.path().join("old"))
            .context("Installed. Previous copy preserved in .exia-connect-previous.")?;
    }
    #[cfg(windows)]
    if !start_link(&binary(&location)) {
        bail!("Installed. Open Exia Connect from your local Programs folder.")
    }
    Ok(location)
}
fn open(path: &Path, hidden: bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("/usr/bin/open");
        if hidden {
            command.arg("-g").arg(path).args(["--args", "--hidden"]);
        } else {
            command.arg(path);
        }
        ensure!(
            command.status()?.success(),
            "Open Exia Connect from Applications."
        );
    }
    #[cfg(windows)]
    {
        let mut command = Command::new(binary(path));
        if hidden {
            command.arg("--hidden");
        }
        command
            .spawn()
            .context("Open Exia Connect from the Start menu.")?;
    }
    Ok(())
}
pub struct Setup {
    icon: Arc<Image>,
    busy: bool,
    error: Option<String>,
    done: bool,
}
impl Setup {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, error: Option<String>) -> Self {
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            weak.upgrade().is_none_or(|v| !v.read(cx).busy)
        });
        Self {
            icon: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!(concat!(env!("OUT_DIR"), "/mark.png")).to_vec(),
            )),
            busy: false,
            error,
            done: false,
        }
    }
    fn begin(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let done = self.done;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let dest = if done { target() } else { install() }?;
                    open(&dest, false)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(()) => {
                        s.done = true;
                        cx.quit();
                    }
                    Err(e) => s.error = Some(crate::friendly::message(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
impl Render for Setup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .id("install")
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(0))
            .text_color(rgb(0xffffff))
            .flex()
            .flex_col()
            .items_center()
            .px_8()
            .py_6()
            .gap_5()
            .child(
                div()
                    .size(px(108.))
                    .flex_none()
                    .rounded(px(25.))
                    .border_1()
                    .border_color(rgb(0x393939))
                    .overflow_hidden()
                    .child(img(self.icon.clone()).size_full()),
            )
            .child(
                div()
                    .text_size(px(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Exia Connect"),
            );
        let label = if self.busy {
            "Installing…"
        } else if self.error.is_some() {
            "Try again"
        } else {
            "Install"
        };
        content = content.child(
            Button::new("install-connect")
                .label(label)
                .tab_stop(true)
                .disabled(self.busy)
                .primary()
                .rounded(px(24.))
                .h(px(48.))
                .w_full()
                .flex_none()
                .on_click(cx.listener(|s, _, _, cx| s.begin(cx))),
        );
        if let Some(message) = &self.error {
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::CircleAlert))
                    .text_size(px(14.))
                    .text_color(rgb(0xffba8c))
                    .child(message.clone()),
            );
        }
        content
    }
}
