//! Aspen fork: a window hidden with `Window::set_shown` is ordered out, so AppKit counts no
//! visible window (the Dock's click then asks the app to reopen), and shown again it is ordered
//! back in, the same window with what was drawn in it; a window opened unshown is never ordered in.
//!
//! It opens real windows, so it runs on a Mac signed in at its screen (over SSH too), on the main
//! thread: `harness = false`, and a failed check aborts the run with the panic's message.

#[cfg(target_os = "macos")]
fn main() {
    use gpui::{
        AppContext as _, Application, Context, IntoElement, Render, Window, WindowOptions, div,
    };
    use gpui_platform_macos::MacPlatform;
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use std::rc::Rc;

    struct Empty;

    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// How many of the app's windows AppKit counts as visible.
    fn visible() -> usize {
        let main_thread = MainThreadMarker::new().expect("on the main thread");
        NSApplication::sharedApplication(main_thread)
            .windows()
            .iter()
            .filter(|window| window.isVisible())
            .count()
    }

    Application::with_platform(Rc::new(MacPlatform::new(false))).run(|cx| {
        cx.spawn(async move |cx| {
            let opening =
                cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Empty)));
            let shown = opening.await.expect("a window opens");
            assert_eq!(visible(), 1, "the window opened shown is ordered in");
            shown
                .update(cx, |_, window, cx| {
                    assert!(window.set_shown(false, cx), "the window can hide");
                    assert!(!window.is_shown());
                })
                .unwrap();
            assert_eq!(visible(), 0, "the hidden window is ordered out");
            shown
                .update(cx, |_, window, cx| {
                    assert!(window.set_shown(true, cx));
                    assert!(window.is_shown());
                })
                .unwrap();
            assert_eq!(visible(), 1, "the window shown again is ordered back in");

            let unshown_options = WindowOptions {
                show: false,
                focus: false,
                ..WindowOptions::default()
            };
            let opening =
                cx.update(|cx| cx.open_window(unshown_options, |_, cx| cx.new(|_| Empty)));
            let unshown = opening.await.expect("a window opens unshown");
            unshown
                .update(cx, |_, window, _| assert!(!window.is_shown()))
                .unwrap();
            assert_eq!(visible(), 1, "the window opened unshown is not ordered in");
            unshown
                .update(cx, |_, window, cx| assert!(window.set_shown(true, cx)))
                .unwrap();
            assert_eq!(visible(), 2, "the window opened unshown shows when asked");
            println!("hide: ok");
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

#[cfg(not(target_os = "macos"))]
fn main() {}
