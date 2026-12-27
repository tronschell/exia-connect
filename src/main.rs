#![cfg_attr(windows, windows_subsystem = "windows")]

mod account;
mod assets;
mod device;
mod friendly;
mod identity;
mod install_lock;
mod installer;
mod notice;
mod panel;
mod release;
mod service;
mod setup;
mod startup;
mod tray;
#[cfg(not(target_os = "macos"))]
mod tv;
#[cfg(target_os = "macos")]
#[path = "tv_mac.rs"]
mod tv;
mod tvs;
mod ui;
mod update;
mod wireless;

use anyhow::Result;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{
    App, AppContext, Bounds, QuitMode, WindowBackgroundAppearance, WindowBounds, WindowOptions, px,
    rgb, size,
};

fn main() -> Result<()> {
    // Both the device transport and the signing client request this provider.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let setup = setup::requested();
    let mut failed_update = None;
    if setup && let Some(request) = setup::update_request() {
        match setup::apply_update(&request) {
            Ok(()) => return Ok(()),
            Err(e) => failed_update = Some(friendly::message(&e)),
        }
    }
    let hidden = !setup && std::env::args().any(|a| a == "--hidden");
    #[cfg(windows)]
    if !setup && !tray::only(!hidden) {
        return Ok(());
    }
    if !setup {
        isideload::init().map_err(|_| anyhow::anyhow!("Could not initialize device support."))?;
    }
    // Setup quits with its window. Connect itself keeps running in the menu bar or tray.
    let application = gpui_kit::application()
        .with_assets(assets::Assets)
        .with_quit_mode(if setup {
            QuitMode::LastWindowClosed
        } else {
            QuitMode::Explicit
        });
    let application = if (cfg!(windows) && hidden) || (cfg!(target_os = "macos") && !setup) {
        application.with_windowing(gpui_kit::WindowingRequest::Headless)
    } else {
        application
    };
    #[cfg(target_os = "macos")]
    application.on_reopen(ui::show);
    application.run(move |cx: &mut App| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        panel::fonts(cx);
        Theme::update(cx, |t| {
            t.font_family = "Geist".into();
            t.mono_font_family = "Geist Mono".into();
            t.font_size = px(15.);
            t.radius = px(12.);
            t.colors.background = panel::white(0.);
            t.colors.foreground = rgb(0xffffff).into();
            t.colors.switch = panel::white(0.22);
            t.colors.switch_thumb = rgb(0xffffff).into();
            t.colors.muted_foreground = panel::white(0.6);
            t.colors.caret = rgb(0xffffff).into();
            t.colors.border = rgb(0x2a2a2a).into();
            t.colors.ring = rgb(0x1fd1a5).into();
            t.colors.primary = rgb(0xffffff).into();
            t.colors.primary_foreground = rgb(0x050505).into();
            t.colors.primary_hover = rgb(0xe3e3e3).into();
            t.colors.primary_active = rgb(0xcecece).into();
            t.colors.button_warning = rgb(0xf4c430).into();
            t.colors.button_warning_foreground = rgb(0x000000).into();
            t.colors.button_warning_hover = rgb(0xffd24a).into();
            t.colors.button_warning_active = rgb(0xd7ab20).into();
        });
        if setup {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(panel::WIDTH), px(286.)),
                    cx,
                ))),
                app_id: Some("com.projectexia.connect.setup".into()),
                titlebar: None,
                window_background: WindowBackgroundAppearance::Transparent,
                is_resizable: false,
                ..Default::default()
            };
            match gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("Install Exia Connect");
                tray::glass(window, false);
                cx.new(|cx| setup::Setup::new(window, cx, failed_update))
            }) {
                Ok(_) => cx.activate(true),
                Err(e) => {
                    eprintln!("Could not open setup. {e}");
                    cx.quit();
                }
            }
            return;
        }
        startup::first();
        ui::launch(hidden || startup::launched_at_login(), cx);
    });
    Ok(())
}
