//! The GPUI client for Linux, macOS, Windows, and iOS.

use aspen_client_io::Io;
use gpui_kit::*;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let io = match Io::new() {
        Ok(io) => io,
        Err(error) => {
            log::error!("{error}");
            std::process::exit(1);
        }
    };
    let profile = match io.profile() {
        Ok(profile) => profile,
        Err(error) => {
            log::error!("{error}");
            std::process::exit(1);
        }
    };
    application()
        .with_assets(aspen_gpui::icons::Assets::default())
        .run(move |cx| {
            gpui_kit::init(cx);
            if let Err(error) = aspen_gpui::fonts::install(cx) {
                log::error!("{error}");
                cx.quit();
                return;
            }
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1100.), px(720.)), cx)),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| aspen_gpui::Root::new(io, profile, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

#[cfg(not(target_os = "ios"))]
fn application() -> Application {
    gpui_kit::application()
}

#[cfg(target_os = "ios")]
fn application() -> Application {
    Application::with_platform(gpui_platform_ios::current_platform(false))
}
