//! Aspen fork: a screen reader asking the app what has focus is told the element the app focused,
//! not the window. It asks as the system's accessibility server does on a screen reader's behalf,
//! through `NSApplication`, which asks the key window's first responder: GPUI's view, which passes
//! the question to the content view AccessKit's adapter serves. The window is key only while the
//! app is active, so the test makes it active, taking the keyboard from whatever app had it.
//!
//! It opens a real window, so it runs on a Mac signed in at its screen (over SSH too), on the main
//! thread: `harness = false`, and a failed check aborts the run with the panic's message.

#[cfg(target_os = "macos")]
fn main() {
    use gpui::{
        AppContext as _, Application, Context, FocusHandle, InteractiveElement as _, IntoElement,
        ParentElement as _, Render, Role, StatefulInteractiveElement as _, Window, WindowOptions,
        div,
    };
    use gpui_platform_macos::MacPlatform;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;
    use std::rc::Rc;
    use std::time::Duration;

    const LABEL: &str = "Deployment URL";

    struct Field {
        focus: FocusHandle,
    }

    impl Render for Field {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(
                div()
                    .id("field")
                    .track_focus(&self.focus)
                    .role(Role::TextInput)
                    .aria_label(LABEL),
            )
        }
    }

    /// The role and name (title) of what the app says has focus, as the accessibility server asks
    /// it.
    fn focused() -> (String, String) {
        let main_thread = MainThreadMarker::new().expect("on the main thread");
        let app = NSApplication::sharedApplication(main_thread);
        autoreleasepool(|_| {
            // SAFETY: NSAccessibility's methods, on the main thread: the element an object or nil,
            // its role and title an `NSString` or nil.
            unsafe {
                let element: Option<Retained<AnyObject>> =
                    msg_send![&*app, accessibilityFocusedUIElement];
                let Some(element) = element else {
                    return (String::new(), String::new());
                };
                let said = |said: Option<Retained<NSString>>| {
                    said.map_or_else(String::new, |said| said.to_string())
                };
                (
                    said(msg_send![&*element, accessibilityRole]),
                    said(msg_send![&*element, accessibilityTitle]),
                )
            }
        })
    }

    Application::with_platform(Rc::new(MacPlatform::new(false))).run(|cx| {
        cx.spawn(async move |cx| {
            let opening = cx.update(|cx| {
                cx.activate(true);
                cx.open_window(WindowOptions::default(), |window, cx| {
                    cx.new(|cx| {
                        let focus = cx.focus_handle();
                        window.focus(&focus, cx);
                        Field { focus }
                    })
                })
            });
            opening.await.expect("a window opens");
            // The first question turns accessibility on; the tree follows with a frame.
            let mut answer = focused();
            for _ in 0..50 {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                answer = focused();
                if answer.0 != "AXWindow" {
                    break;
                }
            }
            assert_eq!(
                answer,
                ("AXTextField".to_owned(), LABEL.to_owned()),
                "what has focus is the field the app focused"
            );
            println!("focus: ok");
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

#[cfg(not(target_os = "macos"))]
fn main() {}
