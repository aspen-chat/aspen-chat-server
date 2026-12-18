//! Breaks the app's screens on purpose, headlessly against a running deployment:
//! `cargo run -p aspen_gpui --example route_error -- http://127.0.0.1:19500 <directory>`.
//! A panic while the screen beside the sidebar is prepainted, or painted, shows its error in its
//! place with the rail and the sidebar still there and working; so does one in the sidebar, the
//! rail staying, and one in what the window shows as a whole. Trying again while it is still
//! broken shows the error again, and once it is well the screen. Saves each in the directory. The
//! deployment must allow registration without an invite. Debug builds alone can break a screen.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[cfg(debug_assertions)]
fn main() {
    driven::main();
}

#[cfg(not(debug_assertions))]
fn main() {
    eprintln!("only a debug build can break its screens");
    std::process::exit(1);
}

#[cfg(debug_assertions)]
mod driven {
    use super::support;
    use aspen_client_api::operations;
    use aspen_client_core::i18n::tr;
    use aspen_client_io::Io;
    use aspen_gpui::contained::breaking::{self, Step};
    use aspen_wire::ChannelId;
    use futures::executor::block_on;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::*;
    use serde_json::json;
    use std::path::PathBuf;
    use support::drive::{click_within, message_row, open_channel, save, settle_on, sign_in};

    const SCREEN: &str = "the screen beside the sidebar";
    const SIDEBAR: &str = "the sidebar";
    const WINDOW: &str = "what the window shows";
    const MESSAGE: &str = "a message";

    /// What a frame holds of the screens.
    #[derive(Debug, PartialEq, Eq)]
    struct Shown {
        rail: bool,
        sidebar: bool,
        conversation: bool,
        error: bool,
    }

    const WHOLE: Shown = Shown {
        rail: true,
        sidebar: true,
        conversation: true,
        error: false,
    };

    struct Driven {
        cx: HeadlessAppContext,
        window: AnyWindowHandle,
        directory: PathBuf,
    }

    impl Driven {
        /// Waits until the window shows `expected`.
        fn shows(&mut self, what: &str, expected: &Shown) {
            let mut last = None;
            settle_on(
                &mut self.cx,
                self.window,
                &format!("{what}, as {expected:?},"),
                |window| {
                    let shown = Shown {
                        rail: window.try_find("rail-add-community").is_some(),
                        sidebar: window
                            .try_find_by_label(&tr::layout::resize_pane(tr::layout::channel_list()))
                            .is_some(),
                        conversation: window.try_find("messages").is_some(),
                        error: window
                            .try_find_by_label(&tr::route_error_heading())
                            .is_some(),
                    };
                    if last.as_ref() != Some(&shown) {
                        println!("{what}: {shown:?}");
                    }
                    let settled = shown == *expected;
                    last = Some(shown);
                    settled
                },
            );
        }

        fn break_screen(&mut self, broken: Option<(&'static str, Step)>) {
            breaking::set(broken);
            self.cx
                .update_window(self.window, |_, window, _| window.refresh())
                .unwrap();
        }

        fn press(&mut self, label: &str) {
            click_within(&mut self.cx, self.window, "route-error", label);
        }

        fn open(&mut self, channel: ChannelId) {
            open_channel(&mut self.cx, self.window, channel);
        }

        fn save(&mut self, name: &str) {
            save(&mut self.cx, self.window, &self.directory, name);
        }
    }

    pub fn main() {
        let mut args = std::env::args().skip(1);
        let origin = args.next().expect("the deployment's origin");
        let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
        std::fs::create_dir_all(&directory).unwrap();
        let io = Io::new().unwrap();
        let name = support::register(&io, &origin);
        let other = support::register(&io, &origin);
        let owner = support::signed_in(&io, &origin, &name);
        let writer = support::signed_in(&io, &origin, &other);
        let community = support::shared_community(&owner, &writer);
        let first = support::new_channel(&owner, community.id, "first");
        let second = support::new_channel(&owner, community.id, "second");
        let [in_first, in_second] = [first, second]
            .map(|channel| support::post(&io, &origin, &other, &channel, "Still here"));

        let mut cx = support::drive::app();
        let window = sign_in(&mut cx, &io, &origin, &name);
        let mut app = Driven {
            cx,
            window,
            directory,
        };
        let shows_message = |app: &mut Driven, message| {
            settle_on(&mut app.cx, app.window, "the message", |window| {
                message_row(window, message).is_some()
            });
        };
        app.open(first);
        app.shows("the channel", &WHOLE);
        shows_message(&mut app, in_first);

        let failed = Shown {
            conversation: false,
            error: true,
            ..WHOLE
        };
        for step in [Step::Prepaint, Step::Paint] {
            app.break_screen(Some((SCREEN, step)));
            app.shows(&format!("{step:?} failing"), &failed);
            app.save(&format!("screen-{step:?}").to_lowercase());
            // Still broken: the error again, and at another channel of the list, which works.
            app.press(&tr::retry());
            app.shows("trying again in vain", &failed);
            app.open(second);
            app.shows("another channel in vain", &failed);
            app.break_screen(None);
            app.shows("what failed, until it is asked for again", &failed);
            app.press(&tr::retry());
            app.shows("trying again", &WHOLE);
            shows_message(&mut app, in_second);
            app.open(first);
            shows_message(&mut app, in_first);
        }

        // A screen that failed is drawn afresh where the reader goes next.
        app.break_screen(Some((SCREEN, Step::Prepaint)));
        app.shows("failing again", &failed);
        app.break_screen(None);
        app.open(second);
        app.shows("the next channel", &WHOLE);
        shows_message(&mut app, in_second);

        app.break_screen(Some((SIDEBAR, Step::Prepaint)));
        app.shows(
            "the sidebar failing",
            &Shown {
                sidebar: false,
                ..failed
            },
        );
        app.save("sidebar");
        app.break_screen(None);
        app.press(&tr::retry());
        app.shows("the sidebar again", &WHOLE);

        app.break_screen(Some((WINDOW, Step::Prepaint)));
        app.shows(
            "the window failing",
            &Shown {
                rail: false,
                sidebar: false,
                ..failed
            },
        );
        app.save("window");
        app.break_screen(None);
        app.press(&tr::back_home());
        app.shows("back home", &WHOLE);
        app.open(first);
        shows_message(&mut app, in_first);

        // A message that fails to draw is shown as it was written, until it changes.
        for step in [Step::Prepaint, Step::Paint] {
            app.break_screen(Some((MESSAGE, step)));
            for (channel, message) in [(second, in_second), (first, in_first)] {
                app.open(channel);
                settle_on(&mut app.cx, app.window, "the message plainly", |window| {
                    message_row(window, message).is_some()
                        && window.try_find("message-body").is_none()
                });
                app.shows("a channel of plain messages", &WHOLE);
            }
            app.save(&format!("message-{step:?}").to_lowercase());
            app.break_screen(None);
            let edited = support::request(json!({ "content": format!("Edited at {step:?}") }));
            block_on(writer.call(operations::update_message(&in_first, &edited)))
                .expect("editing the message");
            settle_on(&mut app.cx, app.window, "the message whole", |window| {
                message_row(window, in_first).is_some() && window.try_find("message-body").is_some()
            });
            app.open(second);
            shows_message(&mut app, in_second);
        }
        println!("every screen that failed to draw gave way alone, and came back");
    }
}
