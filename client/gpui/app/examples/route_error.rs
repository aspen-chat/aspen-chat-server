//! Breaks the app's screens on purpose, headlessly against a running deployment:
//! `cargo run -p aspen_gpui --example route_error -- http://127.0.0.1:19500 <directory>`.
//! A panic while the screen beside the sidebar is prepainted, or painted, shows its error in its
//! place with the rail and the sidebar still there and working; so does one in the sidebar, the
//! rail staying, and one in what the window shows as a whole. Trying again while it is still
//! broken shows the error again, and once it is well the screen. A dialog broken as it is built,
//! prepainted, or painted closes each time it opens, a toast saying so, with what is beneath it,
//! the focus among it, as it was: the window under a dialog and under Settings, Settings under
//! About, and a form under the question whether to discard what it holds. Saves each in the
//! directory. The deployment must allow registration without an invite. Debug builds alone can
//! break a screen.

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
    use support::drive::{
        clear_toasts, click, click_label, click_within, input, message_row, open_channel, press,
        save, settle_on, sign_in, type_into,
    };

    const SCREEN: &str = "the screen beside the sidebar";
    const SIDEBAR: &str = "the sidebar";
    const WINDOW: &str = "what the window shows";
    const MESSAGE: &str = "a message";
    /// The files that open the dialogs broken, by which they are.
    const ADD_COMMUNITY: &str = "app/src/joining/mod.rs";
    const SETTINGS: &str = "app/src/settings.rs";
    const ABOUT: &str = "app/src/about.rs";
    const CONFIRMATION: &str = "app/src/confirm.rs";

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

    /// The dialogs a frame holds, by their names, and the toasts that say one closed.
    #[derive(Debug, PartialEq, Eq)]
    struct Layers {
        dialogs: Vec<String>,
        told: usize,
    }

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

        /// Waits until the dialogs named `dialogs` alone are open, and one toast says that one
        /// closed if `told`.
        fn layers(&mut self, what: &str, dialogs: &[&str], told: bool) {
            let expected = Layers {
                dialogs: dialogs.iter().map(|name| name.to_string()).collect(),
                told: usize::from(told),
            };
            let mut last = None;
            settle_on(
                &mut self.cx,
                self.window,
                &format!("{what}, as {expected:?},"),
                |window| {
                    let shown = Layers {
                        dialogs: [
                            tr::add_community(),
                            tr::settings::title(),
                            tr::about::heading(),
                            tr::profile::heading(),
                            tr::unsaved::heading(),
                        ]
                        .into_iter()
                        .filter(|name| {
                            window
                                .find_all_by_label(name)
                                .iter()
                                .any(|found| found.role() == Some(Role::Dialog))
                        })
                        .collect(),
                        told: window.find_all("closed-by-failure").len(),
                    };
                    if last.as_ref() != Some(&shown) {
                        println!("{what}: {shown:?}");
                    }
                    let settled = shown == expected;
                    last = Some(shown);
                    settled
                },
            );
        }

        /// What has the focus, which something must.
        fn focus(&mut self) -> FocusHandle {
            self.cx
                .update_window(self.window, |_, window, cx| window.focused(cx))
                .unwrap()
                .expect("something has the focus")
        }

        /// Opens the dialog named `name` over `beneath` by pressing `opener`, closes it with
        /// Escape, and answers what then has the focus, which one that fails must give it to.
        fn closed(&mut self, opener: &'static str, name: &str, beneath: &[&str]) -> FocusHandle {
            self.click_on(opener);
            self.layers(
                &format!("{name}, well"),
                &[beneath, &[name]].concat(),
                false,
            );
            self.escape();
            self.layers(&format!("{name} closed"), beneath, false);
            self.focus()
        }

        fn click_on(&mut self, id: &'static str) {
            settle_on(&mut self.cx, self.window, id, |window| {
                window.try_find(id).is_some()
            });
            self.cx
                .update_window(self.window, |_, window, cx| {
                    let element = window.find(id);
                    click(window, &element, cx);
                })
                .unwrap();
        }

        fn clear_toasts(&mut self) {
            clear_toasts(&mut self.cx, self.window);
        }

        fn escape(&mut self) {
            press(&mut self.cx, self.window, "escape");
        }

        /// Dialogs that fail to draw at `step`, each opened and closed as a person does.
        fn break_dialogs(&mut self, step: Step) {
            let at = format!("{step:?}").to_lowercase();
            let (add, settings, about) = (
                tr::add_community(),
                tr::settings::title(),
                tr::about::heading(),
            );
            let (profile, unsaved) = (tr::profile::heading(), tr::unsaved::heading());
            const ADD: &str = "rail-add-community";
            const OPEN_SETTINGS: &str = "open-settings";
            const OPEN_ABOUT: &str = "settings-about";

            // It closes each time it opens, told of by one toast, and opens once it is well.
            let opener = self.closed(ADD, &add, &[]);
            self.break_screen(Some((ADD_COMMUNITY, step)));
            for time in ["a dialog", "a dialog again"] {
                self.click_on(ADD);
                self.layers(&format!("{time} at {at}"), &[], true);
                self.shows("beneath it", &WHOLE);
                assert_eq!(self.focus(), opener, "{time} at {at}");
            }
            self.save(&format!("dialog-{at}"));
            self.break_screen(None);
            self.clear_toasts();
            self.closed(ADD, &add, &[]);

            // Settings, as it opens and while it is open.
            let opener = self.closed(OPEN_SETTINGS, &settings, &[]);
            self.break_screen(Some((SETTINGS, step)));
            self.click_on(OPEN_SETTINGS);
            self.layers(&format!("Settings at {at}"), &[], true);
            assert_eq!(self.focus(), opener, "Settings at {at}");
            self.clear_toasts();
            self.break_screen(None);
            self.click_on(OPEN_SETTINGS);
            self.layers("Settings, well", &[&settings], false);
            self.break_screen(Some((SETTINGS, step)));
            self.layers(&format!("Settings, open, at {at}"), &[], true);
            self.shows("beneath Settings", &WHOLE);
            assert_eq!(self.focus(), opener, "Settings, open, at {at}");
            self.clear_toasts();
            self.break_screen(None);

            // About over Settings, which stays and goes on.
            self.click_on(OPEN_SETTINGS);
            let opener = self.closed(OPEN_ABOUT, &about, &[&settings]);
            self.break_screen(Some((ABOUT, step)));
            for time in ["About", "About again"] {
                self.click_on(OPEN_ABOUT);
                self.layers(&format!("{time} over Settings at {at}"), &[&settings], true);
                assert_eq!(self.focus(), opener, "{time} at {at}");
            }
            self.save(&format!("about-over-settings-{at}"));
            self.break_screen(None);
            self.clear_toasts();
            self.closed(OPEN_ABOUT, &about, &[&settings]);

            // The question over a form over Settings: the form keeps what was typed, and the
            // focus.
            self.click_on("settings-edit-profile");
            self.layers("the form", &[&settings, &profile], false);
            let name = tr::profile::display_name();
            type_into(&mut self.cx, self.window, &name, "Someone");
            let typing = self.focus();
            self.break_screen(Some((CONFIRMATION, step)));
            for time in ["the question", "the question again"] {
                self.escape();
                self.layers(&format!("{time} at {at}"), &[&settings, &profile], true);
                assert_eq!(self.focus(), typing, "{time} at {at}");
            }
            self.save(&format!("question-{at}"));
            self.break_screen(None);
            self.clear_toasts();
            input(&mut self.cx, self.window, " else");
            settle_on(&mut self.cx, self.window, "what was typed", |window| {
                window
                    .find_all_by_label(&name)
                    .iter()
                    .any(|field| field.value() == Some("Someone else"))
            });
            self.escape();
            self.layers(
                "the question, well",
                &[&settings, &profile, &unsaved],
                false,
            );
            click_label(&mut self.cx, self.window, &tr::unsaved::discard());
            self.layers("the form discarded", &[&settings], false);
            self.escape();
            self.layers("Settings closed", &[], false);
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
        for step in [Step::Build, Step::Prepaint, Step::Paint] {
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
        for step in [Step::Build, Step::Prepaint, Step::Paint] {
            app.break_dialogs(step);
        }
        println!("every screen that failed to draw and every dialog gave way alone, and came back");
    }
}
