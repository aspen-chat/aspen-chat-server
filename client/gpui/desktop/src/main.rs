//! The GPUI client for Linux, macOS, Windows, and iOS.

mod allocator;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod autostart;
#[cfg(not(target_os = "ios"))]
mod background;
#[cfg(not(target_os = "ios"))]
mod file_log;
#[cfg(not(target_os = "ios"))]
mod instance;
#[cfg(target_os = "macos")]
mod login_item;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod tray;
mod shipped {
    include!(concat!(env!("OUT_DIR"), "/shipped.rs"));
}

use aspen_client_io::Io;
use aspen_gpui::background::TrayAction;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::*;

/// The app's id on the desktop, which its desktop entries are named by (`aspen-gpui.desktop`,
/// apart from the Electron app's `aspen`, since both may be installed side by side). Its window
/// carries it as the Wayland app id and the X11 class, so the desktop matches the window to its
/// entry, and on Wayland the window asks for the activation token that lets the tray and a
/// second launch raise it (`background::reveal`) under it; the tray item is known by it too.
const APP_ID: &str = "aspen-gpui";

/// What reaches the window from outside it: a link to open, or `None` to come to the front.
type Handed = Option<String>;

/// What the window is asked from outside it: by another launch, or by the tray.
enum Arrival {
    Handed(Handed),
    Tray(TrayAction),
}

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
    let opened_with_link = launched.is_some();
    let (handed, arriving) = mpsc::unbounded::<Handed>();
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
    // The reader's font files, beside the install's other data.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "macos"))]
    let fonts_dir = data_dir.as_ref().ok().map(|dir| dir.join("fonts"));
    // Where H.264's decoder is looked for, and Cisco's kept once downloaded.
    #[cfg(target_os = "linux")]
    let h264 = data_dir.as_ref().ok().map(|dir| {
        (
            aspen_gpui::h264::Setup::of_install(dir),
            io.clone(),
            profile.storage.clone(),
        )
    });
    let (tray_actions, tray_asked) = mpsc::unbounded::<TrayAction>();
    #[cfg(not(target_os = "ios"))]
    let shell = background::DesktopShell::new(data_dir.as_deref().ok(), tray_actions);
    #[cfg(target_os = "ios")]
    drop(tray_actions);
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
    // macOS's Dock: clicking the app's icon while its window is hidden shows it again.
    app.on_reopen({
        let handed = handed.clone();
        move |_| drop(handed.unbounded_send(None))
    });
    app.run(move |cx| {
        gpui_kit::init(cx);
        #[cfg(target_os = "macos")]
        aspen_gpui::menu_bar::install(cx);
        aspen_gpui::about::install(&shipped::SHIPPED, cx);
        if let Err(error) = aspen_gpui::fonts::install(cx) {
            log::error!("{error}");
            cx.quit();
            return;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "macos"))]
        if let Some(dir) = fonts_dir {
            aspen_gpui::fonts::library::install(dir, cx);
        }
        #[cfg(not(target_os = "ios"))]
        aspen_gpui::background::install(std::rc::Rc::new(shell), cx);
        #[cfg(target_os = "linux")]
        if let Some((setup, io, storage)) = h264 {
            aspen_gpui::h264::install(setup, io, storage, cx);
        }
        // The launch at sign-in opens the window hidden, where the tray or the Dock shows it again;
        // a launch with a link to open shows it.
        let hidden = !opened_with_link && launched_at_login();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1100.), px(720.)), cx)),
            show: !hidden,
            focus: !hidden,
            app_id: Some(APP_ID.to_owned()),
            ..aspen_gpui::title_bar::window_options(&*profile.storage)
        };
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let options = WindowOptions {
            icon: window_icon(),
            ..options
        };
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            aspen_gpui::background::attach(window, cx);
            cx.new(|cx| aspen_gpui::Root::new(io, profile, window, cx))
        });
        cx.spawn(async move |cx| -> Result<()> {
            let (window, root) = opening.await?;
            let mut arrivals = futures::stream::select(
                arriving.map(Arrival::Handed),
                tray_asked.map(Arrival::Tray),
            );
            while let Some(arrival) = arrivals.next().await {
                cx.update_window(window, |_, window, cx| match arrival {
                    Arrival::Handed(handed) => {
                        aspen_gpui::background::reveal(window, cx);
                        if let Some(link) = handed {
                            root.update(cx, |root, cx| root.open_link(link, window, cx));
                        }
                    }
                    Arrival::Tray(action) => aspen_gpui::background::act(action, window, cx),
                })?;
            }
            Ok(())
        })
        .detach_and_log_err(cx);
        if !hidden {
            cx.activate(true);
        }
    });
}

/// The icon X11 reads from the window (`_NET_WM_ICON`): the canopy mark's 128 px export, which
/// the window switcher and task bar scale down. Wayland finds a window's icon through its app id
/// and the launcher entry of that name instead.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    const PNG: &[u8] = include_bytes!("../../../packages/desktop/build/icons/128x128.png");
    image::load_from_memory_with_format(PNG, image::ImageFormat::Png)
        .inspect_err(|error| log::error!("the window's icon could not be decoded: {error}"))
        .ok()
        .map(|decoded| std::sync::Arc::new(decoded.into_rgba8()))
}

/// Whether the system started the app as the reader signed in: with `--background`, as the XDG
/// autostart entry starts it, or by the Apple event macOS opens a login item with, which is read
/// while the app finishes launching (inside `Application::run`).
fn launched_at_login() -> bool {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    return std::env::args_os()
        .skip(1)
        .any(|arg| arg == autostart::BACKGROUND_ARG);
    #[cfg(target_os = "macos")]
    return login_item::launched_at_login();
    #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos")))]
    false
}

#[cfg(not(target_os = "ios"))]
fn application() -> Application {
    gpui_kit::application()
}

#[cfg(target_os = "ios")]
fn application() -> Application {
    Application::with_platform(gpui_platform_ios::current_platform(false))
}
