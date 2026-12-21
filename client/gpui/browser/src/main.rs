//! `aspen-browser`: the desktop client's embedded Chromium, run as a process of its own.
//!
//! The app spawns it the first time it shows a page that needs a browser (a video player, a
//! plugin's view) and speaks `aspen_browser_protocol` to it over its standard input and output.
//! It runs CEF windowless: each view's page is drawn off screen and sent to the app as frames,
//! which the app draws as an image, and the app's input is sent back to the page. Keeping
//! Chromium in a process of its own means the app maps none of it until a page needs it, a crash
//! here does not take the app with it, and on macOS the app's `NSApplication` need not be CEF's.
//!
//! Chromium starts this same executable again for its own subprocesses (renderers, the GPU
//! process, utilities), which `main` hands straight to CEF. The process the app starts takes its
//! standard input and output for the protocol alone (`stdio`), so nothing Chromium or its
//! subprocesses print can reach the app's stream.

mod client;
#[cfg(target_os = "macos")]
mod mac;
mod outbox;
mod shell;
mod stdio;
mod views;

use aspen_browser_protocol::{Command, VERSION};
use cef::args::Args;
use cef::rc::Rc as _;
use cef::{App, CefString, CommandLine, ImplApp, ImplCommandLine, LogSeverity, Settings, WrapApp};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = Args::new();
    // CEF's framework is loaded at run time from the bundle the helper runs in (`mac`).
    #[cfg(target_os = "macos")]
    let executable = std::env::current_exe().expect("the helper's own path");
    #[cfg(target_os = "macos")]
    let _cef = {
        let Some(role) = mac::role(&executable) else {
            eprintln!(
                "aspen-browser: CEF's framework is not in the app bundle beside {}",
                executable.display()
            );
            return ExitCode::FAILURE;
        };
        let Some(loaded) = mac::load(&executable, &role, args.as_main_args()) else {
            eprintln!("aspen-browser: CEF's framework could not be loaded");
            return ExitCode::FAILURE;
        };
        loaded
    };

    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
    let Some(command_line) = args.as_cmd_line() else {
        eprintln!("aspen-browser: the command line could not be read");
        return ExitCode::FAILURE;
    };
    let mut app = AppBuilder::build();
    if command_line.has_switch(Some(&CefString::from("type"))) != 0 {
        // One of Chromium's own subprocesses, which runs until Chromium ends it.
        let code = cef::execute_process(
            Some(args.as_main_args()),
            Some(&mut app),
            std::ptr::null_mut(),
        );
        return ExitCode::from(u8::try_from(code.max(0)).unwrap_or(1));
    }

    let (mut input, output) = match stdio::take() {
        Ok(taken) => taken,
        Err(error) => {
            eprintln!("aspen-browser: standard input and output could not be taken: {error}");
            return ExitCode::FAILURE;
        }
    };
    let (locale, accept_languages) = match aspen_browser_protocol::read::<Command>(&mut input) {
        Ok(Some(Command::Hello {
            version,
            locale,
            accept_languages,
        })) if version == VERSION => (locale, accept_languages),
        Ok(Some(Command::Hello { version, .. })) => {
            eprintln!("aspen-browser: the app speaks version {version}, this helper {VERSION}");
            return ExitCode::FAILURE;
        }
        Ok(other) => {
            eprintln!("aspen-browser: the app began with {other:?}, not hello");
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("aspen-browser: the app's hello could not be read: {error}");
            return ExitCode::FAILURE;
        }
    };
    let Some(profile) = stdio::Profile::create() else {
        return ExitCode::FAILURE;
    };

    // A subprocess with the same switches is not the process the app started.
    if cef::execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        std::ptr::null_mut(),
    ) != -1
    {
        eprintln!("aspen-browser: CEF took the app's process for a subprocess");
        return ExitCode::FAILURE;
    }
    #[cfg(target_os = "macos")]
    mac::install_application();
    let settings = Settings {
        windowless_rendering_enabled: 1,
        no_sandbox: 0,
        // Everything a page keeps (cookies, storage, its cache) stays in memory: the request
        // context of every view has no cache path. CEF still writes its own state under the root,
        // a directory of this run's that goes with it.
        root_cache_path: CefString::from(profile.path()),
        cache_path: CefString::default(),
        persist_session_cookies: 0,
        locale: CefString::from(locale.as_str()),
        accept_language_list: CefString::from(accept_languages.as_str()),
        log_severity: LogSeverity::WARNING,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    let Some(settings) = mac::name_bundle(settings, &executable) else {
        eprintln!(
            "aspen-browser: the bundle around {} cannot be named to CEF",
            executable.display()
        );
        return ExitCode::FAILURE;
    };
    if cef::initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    ) != 1
    {
        eprintln!("aspen-browser: CEF did not start");
        return ExitCode::FAILURE;
    }
    outbox::start(output);
    views::listen(input);
    cef::run_message_loop();
    cef::shutdown();
    profile.remove();
    ExitCode::SUCCESS
}

cef::wrap_app! {
    struct AppBuilder {}

    impl App {
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            // The browser process's switches, which it passes on to its subprocesses.
            if process_type.is_some_and(|kind| !kind.to_string().is_empty()) {
                return;
            }
            let Some(command_line) = command_line else {
                return;
            };
            // Logs go to standard error, which the app passes on, never to a file beside the app.
            command_line.append_switch_with_value(
                Some(&CefString::from("enable-logging")),
                Some(&CefString::from("stderr")),
            );
            // Pages are drawn off screen, so Chromium needs no display server: without one it
            // runs alike under Wayland, X11, and none. Under Wayland it also draws every view at a
            // scale of 1, whatever the view's screen information says.
            #[cfg(target_os = "linux")]
            command_line.append_switch_with_value(
                Some(&CefString::from("ozone-platform")),
                Some(&CefString::from("headless")),
            );
            // Nothing is kept, so there is nothing for the system's keyring to guard.
            command_line.append_switch_with_value(
                Some(&CefString::from("password-store")),
                Some(&CefString::from("basic")),
            );
            #[cfg(target_os = "macos")]
            command_line.append_switch(Some(&CefString::from("use-mock-keychain")));
            // A view is made only once the person asks for it (pressing play, opening a plugin's
            // channel), and the press happens in the app, not the page, so the page is given the
            // gesture a browser would have seen.
            command_line.append_switch_with_value(
                Some(&CefString::from("autoplay-policy")),
                Some(&CefString::from("no-user-gesture-required")),
            );
            // The checks play real pages, which must not be heard on the machine they run on.
            if std::env::var_os("ASPEN_BROWSER_MUTED").is_some() {
                command_line.append_switch(Some(&CefString::from("mute-audio")));
            }
        }
    }
}

impl AppBuilder {
    fn build() -> App {
        Self::new()
    }
}
