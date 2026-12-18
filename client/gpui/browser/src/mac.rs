//! What CEF needs of a process on macOS: its framework, loaded from the app bundle the helper runs
//! in, the sandbox of each of Chromium's subprocesses, and an `NSApplication` that speaks
//! Chromium's protocols.
//!
//! The helper is an app bundle of its own inside the desktop app's
//! (`Contents/Frameworks/aspen-browser.app`, laid out by `client/gpui/desktop/macos/bundle.py`),
//! with CEF's framework in its own `Contents/Frameworks`, beside the helper apps Chromium starts
//! its subprocesses from (`aspen-browser Helper.app`, and its `(GPU)`, `(Renderer)`, `(Plugin)`,
//! and `(Alerts)` variants), each running this same executable under the helper's name.

use cef::application_mac::{CrAppControlProtocol, CrAppProtocol};
use cef::library_loader::LibraryLoader;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEvent, NSResponder};
use objc2_foundation::NSObject;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const FRAMEWORK: &str = "Chromium Embedded Framework.framework";

/// What this process is, by where its executable lies in the bundle.
pub enum Role {
    /// The helper the app starts (`aspen-browser.app/Contents/MacOS`), CEF's browser process.
    Browser,
    /// One of Chromium's subprocesses, started from a helper app inside the browser's bundle
    /// (`Contents/Frameworks/aspen-browser Helper*.app/Contents/MacOS`).
    Subprocess,
}

/// What a process keeps for as long as it runs CEF: the framework loaded, and in a subprocess the
/// sandbox it entered.
pub struct Loaded {
    _library: LibraryLoader,
    _sandbox: Option<cef::sandbox::Sandbox>,
}

/// Which bundle `executable` runs in: a subprocess's helper app lies three levels inside the
/// directory holding CEF's framework, the browser's executable one level beside it. `None` where
/// neither holds the framework, as when the helper runs outside its bundle.
pub fn role(executable: &Path) -> Option<Role> {
    let macos = executable.parent()?;
    if macos.join("../Frameworks").join(FRAMEWORK).is_dir() {
        Some(Role::Browser)
    } else if macos.join("../../..").join(FRAMEWORK).is_dir() {
        Some(Role::Subprocess)
    } else {
        None
    }
}

/// Loads CEF's framework for `role`, a subprocess first entering its sandbox, as CEF's helpers do
/// before anything of the framework runs.
pub fn load(executable: &Path, role: &Role, args: &cef::MainArgs) -> Option<Loaded> {
    let sandbox = match role {
        Role::Browser => None,
        Role::Subprocess => {
            let mut sandbox = cef::sandbox::Sandbox::new();
            sandbox.initialize(args);
            Some(sandbox)
        }
    };
    let library = LibraryLoader::new(executable, matches!(role, Role::Subprocess));
    library.load().then_some(Loaded {
        _library: library,
        _sandbox: sandbox,
    })
}

/// Names to CEF the browser's own bundle and the framework inside it, which CEF would otherwise
/// look for in the outermost app bundle around the executable, the desktop app's. CEF passes both
/// on to its subprocesses. `None` where a path is not UTF-8, which CEF cannot be given.
pub fn name_bundle(mut settings: cef::Settings, executable: &Path) -> Option<cef::Settings> {
    let contents = executable.parent()?.parent()?;
    let bundle = contents.parent()?.to_str()?;
    let framework = contents.join("Frameworks").join(FRAMEWORK);
    settings.main_bundle_path = cef::CefString::from(bundle);
    settings.framework_dir_path = cef::CefString::from(framework.to_str()?);
    Some(settings)
}

/// Whether the application is dispatching an event, which Chromium asks while it handles one.
static HANDLING_SEND_EVENT: AtomicBool = AtomicBool::new(false);

define_class!(
    /// The browser process's `NSApplication`, which speaks the protocols Chromium's message pump
    /// asks of it, as CEF's own examples' applications do.
    #[unsafe(super(NSApplication, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AspenBrowserApplication"]
    struct BrowserApplication;

    unsafe impl CrAppProtocol for BrowserApplication {
        #[unsafe(method(isHandlingSendEvent))]
        fn is_handling_send_event(&self) -> Bool {
            Bool::new(HANDLING_SEND_EVENT.load(Ordering::Relaxed))
        }
    }

    unsafe impl CrAppControlProtocol for BrowserApplication {
        #[unsafe(method(setHandlingSendEvent:))]
        fn set_handling_send_event(&self, handling: Bool) {
            HANDLING_SEND_EVENT.store(handling.as_bool(), Ordering::Relaxed);
        }
    }

    impl BrowserApplication {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let was = HANDLING_SEND_EVENT.swap(true, Ordering::Relaxed);
            // SAFETY: `NSApplication`'s own `sendEvent:`, given the event it was given.
            unsafe {
                let _: () = msg_send![super(self), sendEvent: event];
            }
            HANDLING_SEND_EVENT.store(was, Ordering::Relaxed);
        }
    }
);

/// Makes the process's `NSApplication` the browser's, before CEF starts: the first call of
/// `sharedApplication` on a class makes the shared application of that class. The browser draws
/// only offscreen, so the application is kept out of the Dock and the menu bar by its activation
/// policy rather than by `LSUIElement`, which CEF reads as marking one of its subprocesses.
pub fn install_application() {
    assert!(
        MainThreadMarker::new().is_some(),
        "the helper starts on the main thread"
    );
    // SAFETY: `sharedApplication` on a subclass of `NSApplication`, on the main thread.
    let application: Retained<NSApplication> =
        unsafe { msg_send![BrowserApplication::class(), sharedApplication] };
    debug_assert!(
        application.class() == BrowserApplication::class(),
        "no application was made before the browser's"
    );
    application.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
}
