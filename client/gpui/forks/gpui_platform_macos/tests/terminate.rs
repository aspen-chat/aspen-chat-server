//! Aspen fork: when AppKit is asked to quit the app (`terminate:`, as the Dock's Quit and logging
//! out ask it), it asks the app first (`applicationShouldTerminate:`), and the app's answer
//! (`App::on_should_quit`) holds the quit: the app keeps running while AppKit waits, staying
//! (`App::cancel_quit`) leaves it running, so the next request is asked again, and quitting
//! (`App::quit`) answers the held quit, after which the app quits without being asked again.
//!
//! It runs AppKit's event loop, so it runs on a Mac signed in at its screen (over SSH too), on the
//! main thread: `harness = false`. A failed check, or a run that stops answering for two minutes,
//! ends the process with a failing status.

#[cfg(target_os = "macos")]
fn main() {
    use gpui::Application;
    use gpui_platform_macos::MacPlatform;
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, msg_send, sel};
    use objc2_app_kit::NSApplication;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    fn fail(message: &str) -> ! {
        eprintln!("terminate: {message}");
        std::process::exit(1);
    }

    /// Asks AppKit to quit the app from its own event loop, as the Dock's Quit arrives, rather
    /// than from within the task asking.
    fn ask_appkit_to_quit() {
        let main_thread = MainThreadMarker::new().expect("on the main thread");
        let app = NSApplication::sharedApplication(main_thread);
        unsafe {
            let _: () = msg_send![
                &*app,
                performSelector: sel!(terminate:),
                withObject: std::ptr::null_mut::<AnyObject>(),
                afterDelay: 0.0f64,
            ];
        }
    }

    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(120));
        fail("no answer in two minutes");
    });

    Application::with_platform(Rc::new(MacPlatform::new(false))).run(|cx| {
        let asked = Rc::new(Cell::new(0));
        cx.on_should_quit({
            let asked = asked.clone();
            move |_| {
                asked.set(asked.get() + 1);
                false
            }
        });
        cx.on_app_quit({
            let asked = asked.clone();
            move |_| {
                let asked = asked.get();
                async move {
                    if asked != 2 {
                        fail(&format!("quit after {asked} questions, not 2"));
                    }
                    println!("terminate: ok");
                }
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            let executor = cx.background_executor().clone();
            let until_asked = |times: usize| {
                let asked = asked.clone();
                let executor = executor.clone();
                async move {
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while asked.get() < times {
                        if Instant::now() > deadline {
                            fail(&format!("AppKit asked {} times, not {times}", asked.get()));
                        }
                        executor.timer(Duration::from_millis(50)).await;
                    }
                }
            };
            ask_appkit_to_quit();
            // The app's tasks and timers go on while AppKit waits for the answer.
            until_asked(1).await;
            cx.update(|cx| cx.cancel_quit());
            executor.timer(Duration::from_millis(500)).await;
            if asked.get() != 1 {
                fail("staying asked again");
            }
            // Asked again, so the first quit was answered and the app kept running.
            ask_appkit_to_quit();
            until_asked(2).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    fail("the event loop returned without quitting");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
