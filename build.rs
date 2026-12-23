use resvg::{tiny_skia, usvg};
use std::{env, fs, path::PathBuf};

fn png(mark: &usvg::Tree, width: u32) -> Vec<u8> {
    let scale = width as f32 / mark.size().width();
    let height = (mark.size().height() * scale).round() as u32;
    let mut canvas = tiny_skia::Pixmap::new(width, height).unwrap();
    resvg::render(
        mark,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut canvas.as_mut(),
    );
    canvas.encode_png().expect("Render Connect icon")
}

fn main() {
    println!("cargo:rerun-if-changed=assets/mark.svg");
    let mark = usvg::Tree::from_data(include_bytes!("assets/mark.svg"), &usvg::Options::default())
        .expect("Parse Connect icon");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("mark.png"), png(&mark, 256)).unwrap();
    println!("cargo:rerun-if-changed=assets/logo.svg");
    let logo = usvg::Tree::from_data(include_bytes!("assets/logo.svg"), &usvg::Options::default())
        .expect("Parse Exia logo");
    fs::write(out.join("logo.png"), png(&logo, 60)).unwrap();

    let mut cc = cc::Build::new();
    match env::var("CARGO_CFG_TARGET_OS").unwrap().as_str() {
        "macos" => {
            println!("cargo:rerun-if-changed=native/tray.m");
            cc.file("native/tray.m")
                .flag("-fobjc-arc")
                .compile("connect_tray");
            println!("cargo:rustc-link-lib=framework=AppKit");
            println!("cargo:rustc-link-lib=framework=QuartzCore");
            println!("cargo:rustc-link-lib=framework=UserNotifications");
            println!("cargo:rustc-link-lib=framework=ServiceManagement");
            println!("cargo:rerun-if-env-changed=CONNECT_ICONSET");
            if let Some(folder) = env::var_os("CONNECT_ICONSET") {
                let folder = PathBuf::from(folder);
                fs::create_dir_all(&folder).unwrap();
                for size in [16, 32, 128, 256, 512] {
                    for (suffix, scale) in [("", 1), ("@2x", 2)] {
                        let name = format!("icon_{size}x{size}{suffix}.png");
                        fs::write(folder.join(name), png(&mark, size * scale)).unwrap();
                    }
                }
            }
        }
        "windows" => {
            println!("cargo:rerun-if-changed=native/tray.c");
            cc.file("native/tray.c").compile("connect_tray");
            for lib in ["shell32", "user32", "gdi32", "comctl32", "ole32", "uuid", "advapi32", "dwmapi"] {
                println!("cargo:rustc-link-lib={lib}");
            }
            #[cfg(windows)]
            windows_icon(&mark, &out);
        }
        _ => panic!("Exia Connect supports macOS and Windows."),
    }
}

#[cfg(windows)]
fn windows_icon(mark: &usvg::Tree, out: &std::path::Path) {
    // A single ICO directory followed by PNG frames in increasing size.
    let sizes = [16u32, 24, 32, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut data = Vec::new();
    for size in sizes {
        let frame = png(mark, size);
        let offset = 6 + 16 * sizes.len() + data.len();
        ico.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((frame.len() as u32).to_le_bytes());
        ico.extend((offset as u32).to_le_bytes());
        data.extend(frame);
    }
    ico.extend(data);
    let icon = out.join("connect.ico");
    fs::write(&icon, ico).unwrap();
    // Resource 1: GPUI gives its windows icon 1, so the title bar and taskbar show the mark too.
    let rc = out.join("connect.rc");
    let path = icon.to_string_lossy().replace('\\', "/");
    // Windows names Connect's notifications and Task Manager entry by FileDescription.
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = version.replace('.', ",");
    fs::write(
        &rc,
        format!(
            "1 ICON \"{path}\"\n\
             1 VERSIONINFO FILEVERSION {numbers},0 PRODUCTVERSION {numbers},0\n\
             BEGIN BLOCK \"StringFileInfo\" BEGIN BLOCK \"040904B0\" BEGIN\n\
             VALUE \"FileDescription\", \"Exia Connect\"\n\
             VALUE \"ProductName\", \"Exia Connect\"\n\
             VALUE \"FileVersion\", \"{version}\"\n\
             VALUE \"ProductVersion\", \"{version}\"\n\
             END END BLOCK \"VarFileInfo\" BEGIN VALUE \"Translation\", 0x409, 1200 END END\n"
        ),
    )
    .unwrap();
    embed_resource::compile(rc, embed_resource::NONE)
        .manifest_optional()
        .expect("Embed the Connect icon");
}
