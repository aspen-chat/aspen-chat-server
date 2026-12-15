//! The GPUI client for Linux, macOS, Windows, and iOS.

mod allocator;
#[cfg(not(target_os = "ios"))]
mod file_log;
#[cfg(not(target_os = "ios"))]
mod instance;
mod shipped {
    include!(concat!(env!("OUT_DIR"), "/shipped.rs"));
}

use aspen_client_io::Io;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::*;

/// What reaches the window from outside it: a link to open, or `None` to come to the front.
type Handed = Option<String>;

fn main() {
    #[cfg(not(target_os = "ios"))]
    let data_dir = aspen_client_io::native_profile::data_dir();
    #[cfg(not(target_os = "ios"))]
    file_log::start(data_dir.as_deref().ok().map(file_log::directory));
    #[cfg(target_os = "ios")]
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    allocator::tune();
    // The first `aspen://app/…` link on the command line, as the system launches the app with
    // one it opens.
    let launched = std::env::args_os()
        .skip(1)
        .find_map(|arg| aspen_gpui::app_link(arg.to_str()?).map(str::to_owned));
    let (handed, mut arriving) = mpsc::unbounded::<Handed>();
    #[cfg(not(target_os = "ios"))]
    match &data_dir {
        Ok(dir) => match instance::claim(dir, launched.as_deref(), handed.clone()) {
            instance::Claim::First | instance::Claim::Alone => {}
            instance::Claim::Handed => return,
        },
        Err(error) => log::warn!("running without handing links between launches: {error}"),
    }
    if let Some(link) = launched {
        let _ = handed.unbounded_send(Some(link));
    }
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
    let app = application().with_assets(aspen_gpui::icons::Assets::default());
    // macOS hands over the links it opens as an event, which may come before the app is ready.
    app.on_open_urls({
        let handed = handed.clone();
        move |urls| {
            for url in urls {
                match aspen_gpui::app_link(&url) {
                    Some(link) => drop(handed.unbounded_send(Some(link.to_owned()))),
                    None => log::info!("not opening an address the app does not take"),
                }
            }
        }
    });
    app.run(move |cx| {
        gpui_kit::init(cx);
        aspen_gpui::about::install(&shipped::SHIPPED, cx);
        if let Err(error) = aspen_gpui::fonts::install(cx) {
            log::error!("{error}");
            cx.quit();
            return;
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1100.), px(720.)), cx)),
            ..aspen_gpui::title_bar::window_options(&*profile.storage)
        };
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| aspen_gpui::Root::new(io, profile, window, cx))
        });
        cx.spawn(async move |cx| -> Result<()> {
            let (window, root) = opening.await?;
            while let Some(handed) = arriving.next().await {
                cx.update_window(window, |_, window, cx| match handed {
                    Some(link) => root.update(cx, |root, cx| root.open_link(link, window, cx)),
                    None => window.activate_window(),
                })?;
            }
            Ok(())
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
