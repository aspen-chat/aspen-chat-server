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
#[cfg(target_os = "linux")]
mod shutting_down;
#[cfg(all(unix, not(target_os = "ios")))]
mod terminated;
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

/// The app's id on the desktop, which its desktop entries and icons are named by
/// (`aspen-gpui.desktop`, apart from the Electron app's `aspen`, since both may be installed side
/// by side; `desktop/linux/package.py` installs them). Inside the Flatpak they are named by the
/// Flatpak's id instead ([`app_id`]).
const APP_ID: &str = "aspen-gpui";

/// The id the window and the tray item carry: the Flatpak's own (`com.aspen_chat.client.gpui`)
/// inside one, whose desktop entry is named by it, else [`APP_ID`]. The window carries it as the
/// Wayland app id and the X11 class, so the desktop matches the window to its entry, and on
/// Wayland the window asks for the activation token that lets the tray and a second launch raise
/// it (`background::reveal`) under it.
fn app_id() -> String {
    std::env::var("FLATPAK_ID")
        .ok()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| APP_ID.to_owned())
}

/// What reaches the window from outside it: a link to open, or `None` to come to the front.
type Handed = Option<String>;

/// What the window is asked from outside it: by another launch, by the tray, or by the system
/// ending the app, with SIGTERM or as the machine shuts down.
enum Arrival {
    Handed(Handed),
    Tray(TrayAction),
    Terminated,
}

fn main() {
    #[cfg(not(target_os = "ios"))]
    if answered_of_build() {
        return;
    }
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
    let no_devices = std::env::var_os(aspen_gpui::no_devices::VARIABLE).is_some();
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
    // The files storage serves as never changing, kept beside the install's other data.
    #[cfg(not(target_os = "ios"))]
    let kept_media = data_dir
        .as_ref()
        .ok()
        .map(|dir| (io.clone(), dir.join("media")));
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
    // The system's spell checker, and on Linux the file of the words Hunspell was taught.
    #[cfg(target_os = "linux")]
    let spelling = data_dir
        .as_ref()
        .ok()
        .map(|dir| aspen_gpui::spelling::Setup::of_the_system(dir.join("learned-words.txt")));
    #[cfg(target_os = "macos")]
    let spelling = Some(aspen_gpui::spelling::Setup);
    let (tray_actions, tray_asked) = mpsc::unbounded::<TrayAction>();
    #[cfg(not(target_os = "ios"))]
    let shell = background::DesktopShell::new(data_dir.as_deref().ok(), tray_actions);
    #[cfg(target_os = "ios")]
    drop(tray_actions);
    // Listened for before the app starts, so a SIGTERM while it does is not missed.
    #[cfg(all(unix, not(target_os = "ios")))]
    let terminations = terminated::listen();
    #[cfg(not(all(unix, not(target_os = "ios"))))]
    let terminations = futures::stream::empty::<()>();
    #[cfg(target_os = "linux")]
    let terminations = futures::stream::select(terminations, shutting_down::listen());
    let app = application().with_assets(aspen_gpui::icons::Assets);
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
        if no_devices {
            aspen_gpui::no_devices::install(cx);
        }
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
        if let Some((io, dir)) = kept_media {
            aspen_gpui::Media::install_kept(&io, dir, cx);
        }
        #[cfg(not(target_os = "ios"))]
        aspen_gpui::background::install(std::rc::Rc::new(shell), cx);
        #[cfg(target_os = "linux")]
        if let Some((setup, io, storage)) = h264 {
            aspen_gpui::h264::install(setup, io, storage, cx);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(setup) = spelling {
            let in_flatpak = std::env::var_os("FLATPAK_ID").is_some_and(|id| !id.is_empty());
            aspen_gpui::spelling::install(setup, in_flatpak, profile.storage.clone(), cx);
        }
        // The launch at sign-in opens the window hidden, where the tray or the Dock shows it again;
        // a launch with a link to open shows it.
        let hidden = !opened_with_link && launched_at_login();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1100.), px(720.)), cx)),
            show: !hidden,
            focus: !hidden,
            app_id: Some(app_id()),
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
                futures::stream::select(
                    arriving.map(Arrival::Handed),
                    tray_asked.map(Arrival::Tray),
                ),
                terminations.map(|()| Arrival::Terminated),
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
                    Arrival::Terminated => aspen_gpui::background::terminated(cx),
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

/// Answers a launch whose one argument asks about the build alone, on standard output and before
/// anything else of the app starts, and says whether it did: `--version`; `--attributions`,
/// every package the build ships as the Open Source Attributions page lists them, texts and all,
/// as JSON (`aspen_attributions::Attributions`); `--fonts`, the fallback faces read as the app
/// reads them ([`fonts_found`]); and `--chromium-notices`, the file the page opens for Chromium's
/// notices, failing for a build that ships no Chromium. The Linux packages' check
/// (`desktop/linux/check.py`) and the macOS bundle's (`desktop/macos/bundle.py`) read them.
#[cfg(not(target_os = "ios"))]
fn answered_of_build() -> bool {
    let mut args = std::env::args_os().skip(1);
    let (Some(arg), None) = (args.next(), args.next()) else {
        return false;
    };
    let shipped = &shipped::SHIPPED;
    match arg.to_str() {
        Some("--version") => {
            let commit = match (shipped.commit, shipped.modified) {
                (Some(commit), false) => commit.to_owned(),
                (Some(commit), true) => format!("{commit}, modified"),
                (None, _) => "no commit named".to_owned(),
            };
            println!(
                "{APP_ID} {} ({commit}; GPUI {})",
                aspen_gpui::about::VERSION,
                shipped.gpui
            );
            true
        }
        Some("--attributions") => {
            let listed = aspen_attributions::Attributions::unpack(shipped.attributions)
                .expect("the build packed its own list");
            serde_json::to_writer(std::io::stdout().lock(), &listed)
                .expect("standard output takes the list");
            println!();
            true
        }
        Some("--fonts") => {
            match fonts_found() {
                Ok(found) => println!("{found}"),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
            true
        }
        Some("--chromium-notices") => {
            match aspen_gpui::about::chromium_notices(shipped) {
                Some(path) => println!("{}", path.display()),
                None => {
                    eprintln!("this build ships no Chromium");
                    std::process::exit(1);
                }
            }
            true
        }
        _ => false,
    }
}

/// Where the fallback faces this build draws are found and how many there are, as JSON
/// (`{"fontsource": …, "emoji": …, "faces": …}`), read as the app reads them before its window
/// opens (`aspen_gpui::fonts::add_bundled`), every file they name checked. Fails, naming what is
/// missing, where they are not all there, and on a system whose build draws the system's faces
/// instead (`aspen_attributions::draws_fallback_fonts`).
#[cfg(not(target_os = "ios"))]
fn fonts_found() -> Result<serde_json::Value, String> {
    use aspen_gpui::fonts::bundled;
    let os = std::env::consts::OS;
    if !aspen_attributions::draws_fallback_fonts(os) {
        return Err(format!(
            "the build for {os} draws the system's faces, not Aspen's"
        ));
    }
    let roots = bundled::Roots::find()?;
    let (_, faces) = bundled::read(&roots)?;
    Ok(serde_json::json!({
        "fontsource": roots.fontsource.display().to_string(),
        "emoji": roots.emoji.display().to_string(),
        "faces": faces.len(),
    }))
}

/// The window's icon: the canopy mark's 128 px export, which the window switcher and task bar
/// scale down. X11 reads it from the window (`_NET_WM_ICON`), and Wayland from xdg-toplevel-icon-v1
/// where the compositor has it (the `gpui_platform_linux` fork); a compositor without it finds the
/// icon through the app id and the launcher entry of that name.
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

#[cfg(test)]
mod tests {
    use aspen_attributions::{Attributions, PartKind};
    use std::collections::BTreeSet;
    use std::path::Path;

    /// Every crate `cargo tree` says `package` of the workspace at `workspace` links on this
    /// machine, by name and version, but those of this repository other than the forks.
    fn crates_of(repository: &Path, workspace: &Path, package: &str) -> BTreeSet<(String, String)> {
        let output = std::process::Command::new(env!("CARGO"))
            .args([
                "tree",
                "--locked",
                "--offline",
                "--edges",
                "normal",
                "--prefix",
                "none",
            ])
            .args(["--format", "{p}", "--package", package, "--manifest-path"])
            .arg(workspace.join("Cargo.toml"))
            .output()
            .expect("cargo runs");
        assert!(
            output.status.success(),
            "cargo tree of {package}: {}\nIf its crates are not downloaded yet: cargo fetch \
             --locked --manifest-path {}",
            String::from_utf8_lossy(&output.stderr),
            workspace.join("Cargo.toml").display()
        );
        let repository = repository.canonicalize().expect("the checkout is there");
        let forks = repository.join("client/gpui/forks");
        String::from_utf8(output.stdout)
            .expect("cargo writes text")
            .lines()
            .filter_map(|line| {
                let mut words = line.splitn(3, ' ');
                let name = words.next()?.to_owned();
                let version = words.next()?.strip_prefix('v')?.to_owned();
                // A package at a path is written with its directory: `(/…/desktop)`.
                let path = words
                    .next()
                    .and_then(|rest| rest.strip_prefix('('))
                    .and_then(|rest| rest.split(')').next())
                    .filter(|rest| rest.starts_with('/'))
                    .map(|rest| Path::new(rest).canonicalize().expect("the path is there"));
                match path {
                    Some(path) if path.starts_with(&repository) && !path.starts_with(&forks) => {
                        None
                    }
                    _ => Some((name, version)),
                }
            })
            .collect()
    }

    #[test]
    fn the_attributions_list_every_crate_of_each_helper_shipped() {
        let listed = Attributions::unpack(crate::shipped::SHIPPED.attributions)
            .expect("the build packed its own list");
        let desktop = listed
            .parts
            .iter()
            .filter(|part| part.kind == PartKind::Desktop)
            .flat_map(|part| &part.packages)
            .map(|package| {
                (
                    package.name.clone(),
                    package.version.clone().unwrap_or_default(),
                )
            })
            .collect::<BTreeSet<_>>();
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let helpers = aspen_attributions::helpers::read(&repository, std::env::consts::OS)
            .expect("the helpers' list reads");
        for helper in helpers {
            let crates = crates_of(
                &repository,
                &repository.join(&helper.workspace),
                &helper.package,
            );
            assert!(
                !crates.is_empty(),
                "{} is built from no crate",
                helper.package
            );
            let missing = crates.difference(&desktop).collect::<Vec<_>>();
            assert!(
                missing.is_empty(),
                "the attributions leave out crates {} ships: {missing:?}",
                helper.executable
            );
        }
    }
}
