#![cfg_attr(windows, windows_subsystem = "windows")]

mod account;
mod device;
mod friendly;
mod install_lock;
mod installer;
mod release;
mod service;
mod setup;
mod tray;
mod tv;
mod ui;
mod update;

use anyhow::Result;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{
    App, AppContext, Bounds, QuitMode, TitlebarOptions, WindowBounds, WindowOptions, px, rgb, size,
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
    if !setup {
        isideload::init().map_err(|_| anyhow::anyhow!("Could not initialize device support."))?;
    }
    let application = gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::LastWindowClosed);
    #[cfg(target_os = "macos")]
    application.on_reopen(tray::reopen);
    application.run(move |cx: &mut App| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        Theme::update(cx, |t| {
            t.font_size = px(15.);
            t.radius = px(12.);
            t.colors.background = rgb(0x000000).into();
            t.colors.foreground = rgb(0xffffff).into();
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
                    size(px(396.), px(316.)),
                    cx,
                ))),
                window_min_size: Some(size(px(360.), px(316.))),
                app_id: Some("com.projectexia.connect.setup".into()),
                titlebar: Some(TitlebarOptions {
                    title: Some("Install Exia Connect".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            match gpui_kit::open_window(options, cx, |window, cx| {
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
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(524.), px(494.)),
                cx,
            ))),
            window_min_size: Some(size(px(470.), px(330.))),
            app_id: Some("com.projectexia.connect".into()),
            titlebar: Some(TitlebarOptions {
                title: Some("Exia Connect".into()),
                ..Default::default()
            }),
            show: !hidden,
            focus: !hidden,
            ..Default::default()
        };
        let result = gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| ui::View::new(window, cx))
        });
        if let Err(e) = result {
            eprintln!("Unable to open Exia Connect. {e}");
            cx.quit();
        } else if !hidden {
            cx.activate(true);
        }
    });
    Ok(())
}
