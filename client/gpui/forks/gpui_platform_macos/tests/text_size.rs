//! Aspen fork: the system's Text size (`text_size`), read and followed as System Settings changes
//! it, on a Mac.
//!
//! - **Followed live.** A `TextSize` reads a domain of the test's own, [`DOMAIN`], which another
//!   process (this binary, started with `--write`) writes, as System Settings writes
//!   `com.apple.universalaccess`. Each change is heard; a rewrite of the same notch is not
//!   reported; a burst of writes faster than `SETTLE`, as a drag across notches makes, is reported
//!   once, at the last; a removed value is the default; and once dropped it hears nothing. The
//!   domain's plist is deleted before and after the run. A volatile domain cannot stand in for it:
//!   it lives in one process, and what is tested is hearing another's write.
//! - **Given at launch.** The platform reads `com.apple.universalaccess` through a suite, whose
//!   search list begins with the argument domain, so the test starts itself (`--launched`) with
//!   `-FontSizeCategory '{global = AX2;}'` and the app it makes reports 24/13, whatever the
//!   Mac's own setting is. Nothing of the Mac's own settings is written.
//!
//! It runs on the main thread, `harness = false`, and a failed check aborts the run with the
//! panic's message.

#[cfg(target_os = "macos")]
const DOMAIN: &str = "com.aspen-chat.gpui-platform-macos.text-size-test";

/// The time between the writes of a burst: each is heard on its own, and five of them take less
/// than `SETTLE`, as a quick drag across notches does.
#[cfg(target_os = "macos")]
const BURST_GAP: std::time::Duration = std::time::Duration::from_millis(10);

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--write") => write(&args[2], &args[3..]),
        Some("--launched") => launched(),
        _ => {
            followed_live();
            given_at_launch();
        }
    }
}

/// Writes each of `globals` to `domain`'s `FontSizeCategory` in turn, [`BURST_GAP`] apart; `-`
/// removes the key.
#[cfg(target_os = "macos")]
fn write(domain: &str, globals: &[String]) {
    use core_foundation::base::TCFType;
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::string::CFString;
    use core_foundation_sys::preferences::{CFPreferencesAppSynchronize, CFPreferencesSetAppValue};

    let domain = CFString::new(domain);
    let key = CFString::new("FontSizeCategory");
    for (index, global) in globals.iter().enumerate() {
        if index > 0 {
            std::thread::sleep(BURST_GAP);
        }
        let value = (global != "-").then(|| {
            CFDictionary::from_CFType_pairs(&[(CFString::new("global"), CFString::new(global))])
        });
        // SAFETY: CFPreferences takes a key, a property list value or null, and a domain, each a
        // live CF object for the call.
        unsafe {
            CFPreferencesSetAppValue(
                key.as_concrete_TypeRef(),
                value
                    .as_ref()
                    .map_or(std::ptr::null(), |value| value.as_CFTypeRef()),
                domain.as_concrete_TypeRef(),
            );
            assert!(CFPreferencesAppSynchronize(domain.as_concrete_TypeRef()) != 0);
        }
    }
}

/// The app's platform, made in a process started with the setting as a launch argument.
#[cfg(target_os = "macos")]
fn launched() {
    use gpui::Application;
    use gpui_platform_macos::MacPlatform;
    use std::rc::Rc;

    Application::with_platform(Rc::new(MacPlatform::new(false))).run(|cx| {
        println!("factor {}", cx.text_scale_factor());
        cx.quit();
    });
}

#[cfg(target_os = "macos")]
fn followed_live() {
    use core_foundation::runloop::{CFRunLoop, kCFRunLoopDefaultMode};
    use gpui_platform_macos::text_size::TextSize;
    use objc2::MainThreadMarker;
    use std::cell::Cell;
    use std::process::Command;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    /// Deletes the test's domain when made and when dropped, so a failed run leaves nothing.
    struct Scrubbed;

    impl Scrubbed {
        fn scrub() {
            // Fails when there is nothing to delete, which is as wanted.
            let _ = Command::new("/usr/bin/defaults")
                .args(["delete", DOMAIN])
                .output();
            let home = std::env::var_os("HOME").expect("HOME is set");
            let plist = std::path::Path::new(&home)
                .join("Library/Preferences")
                .join(format!("{DOMAIN}.plist"));
            match std::fs::remove_file(&plist) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("{}: {error}", plist.display()),
            }
        }
    }

    impl Drop for Scrubbed {
        fn drop(&mut self) {
            Scrubbed::scrub();
        }
    }

    /// Runs the main run loop, which drains the main queue, for 10 ms.
    fn turn() {
        // SAFETY: the default mode, a static CF string.
        let mode = unsafe { kCFRunLoopDefaultMode };
        CFRunLoop::run_in_mode(mode, Duration::from_millis(10), false);
    }

    /// Writes `globals` from another process, the main run loop running meanwhile, so each write
    /// is heard as it is made and read at once by anything that does not wait.
    fn write(globals: &[&str]) {
        let mut writer = Command::new(std::env::current_exe().expect("the test's own path"))
            .arg("--write")
            .arg(DOMAIN)
            .args(globals)
            .spawn()
            .expect("the writer starts");
        let status = loop {
            match writer.try_wait().expect("the writer is waited for") {
                Some(status) => break status,
                None => turn(),
            }
        };
        assert!(status.success(), "the writer wrote {globals:?}");
    }

    fn run_for(time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            turn();
        }
    }

    Scrubbed::scrub();
    let _scrubbed = Scrubbed;
    let main_thread = MainThreadMarker::new().expect("on the main thread");
    let text_size = TextSize::follow(DOMAIN, main_thread).expect("a suite of the test's domain");
    assert_eq!(text_size.factor(), 1., "an absent value is the default");
    let changes = Rc::new(Cell::new(0));
    text_size.on_change(Box::new({
        let changes = changes.clone();
        move || changes.set(changes.get() + 1)
    }));
    let settled = Duration::from_millis(1500);

    write(&["AX2"]);
    run_for(settled);
    assert_eq!(text_size.factor(), 24. / 13., "AX2 heard");
    assert_eq!(changes.get(), 1, "one change, reported once");

    write(&["AX2"]);
    run_for(settled);
    assert_eq!(
        changes.get(),
        1,
        "the same notch written again is no change"
    );

    write(&["XL", "XXL", "XXXL", "AX1", "AX3"]);
    run_for(settled);
    assert_eq!(text_size.factor(), 29. / 13., "the last of a burst is read");
    assert_eq!(changes.get(), 2, "a burst is reported once");

    write(&["-"]);
    run_for(settled);
    assert_eq!(text_size.factor(), 1., "a removed value is the default");
    assert_eq!(changes.get(), 3);

    drop(text_size);
    write(&["S"]);
    run_for(settled);
    assert_eq!(changes.get(), 3, "nothing is heard once dropped");
    println!("followed live: ok");
}

#[cfg(target_os = "macos")]
fn given_at_launch() {
    use std::process::Command;

    let output = Command::new(std::env::current_exe().expect("the test's own path"))
        .args(["--launched", "-FontSizeCategory", "{global = AX2;}"])
        .output()
        .expect("the app starts");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "the app ran: {output:?}");
    let factor: f32 = said
        .lines()
        .find_map(|line| line.strip_prefix("factor "))
        .unwrap_or_else(|| panic!("the app said its factor: {said}"))
        .parse()
        .expect("a number");
    assert_eq!(factor, 24. / 13., "the launch argument is read");
    println!("given at launch: ok");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
