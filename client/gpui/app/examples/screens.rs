//! Drives the app's screens headlessly against a running deployment and saves each as a PNG,
//! rendered by GPUI's offscreen renderer, so no window opens on the desktop:
//! `cargo run -p aspen_gpui --example screens -- http://127.0.0.1:18640 <directory>`.
//! Registers an account to sign in with, so the deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
mod support;

use aspen_client_core::i18n::tr;
use aspen_client_core::net::{MemoryStorage, Storage, VaultBackend, VaultRead};
use aspen_client_io::{Io, Profile};
use aspen_gpui::Root;
use futures::future::LocalBoxFuture;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &name, &other);

    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(gpui_renderer_wgpu::CosmicTextSystem::new("Noto Sans")),
        Arc::new(aspen_gpui::icons::Assets::default()),
        || {
            gpui_kit::platform::current_headless_renderer()
                .map(|renderer| renderer.map(|renderer| renderer as _))
        },
    );
    // The network answers on its own threads, in real time.
    cx.allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        aspen_gpui::fonts::install(cx).unwrap();
        // Motion is timed on the executor's clock, which stands still here, so a dialog would
        // stay faded out; with motion reduced, each screen is captured as it settles.
        cx.set_reduce_motion(true);
    });
    // Nothing is kept past the drive: no keyring, no files. A second window over the same
    // storage and vault stands for the app opened again.
    let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
    let kept = Rc::new(Kept::default());
    let refusing = |cx: &mut HeadlessAppContext| {
        let profile = Profile {
            storage: Rc::new(MemoryStorage::default()),
            vault: Some(Rc::new(Refusing)),
            page_origin: None,
        };
        open(cx, &io, profile)
    };

    // An install that has not answered is asked its age before anything else, and one that says
    // no is shown only the refusal.
    let window = refusing(&mut cx);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::age_gate::question())
            .is_some()
    });
    save(&mut cx, window, &directory, "age-gate");
    click_label(&mut cx, window, &tr::age_gate::no());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::age_gate::blocked()).is_some()
    });
    save(&mut cx, window, &directory, "age-gate-refused");

    let window = refusing(&mut cx);
    answer_yes(&mut cx, window);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::saved_sign_ins::continue_without_saving())
            .is_some()
    });
    save(&mut cx, window, &directory, "saved-sign-ins-unavailable");
    click_label(
        &mut cx,
        window,
        &tr::saved_sign_ins::continue_without_saving(),
    );
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::deployment_url_label())
            .is_some()
    });

    // A first launch asks for the deployment, then welcomes the person to it.
    let profile = Profile {
        storage: storage.clone(),
        vault: Some(kept.clone()),
        page_origin: None,
    };
    let window = open(&mut cx, &io, profile);
    answer_yes(&mut cx, window);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::deployment_url_label())
            .is_some()
    });
    save(&mut cx, window, &directory, "server-form");
    type_into(&mut cx, window, &tr::deployment_url_label(), &origin);
    click_label(&mut cx, window, &tr::r#continue());
    let welcome = support::welcome(&io, &origin);
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&welcome).is_some()
    });
    // Its icon is read and drawn after the welcome's words.
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "welcome");

    click_label(&mut cx, window, &tr::change_server());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::back_to_sign_in()).is_some()
    });
    save(&mut cx, window, &directory, "change-server");
    click_label(&mut cx, window, &tr::back_to_sign_in());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&welcome).is_some()
    });

    type_into(&mut cx, window, &tr::username_label(), &name);
    type_into(&mut cx, window, &tr::password_label(), support::PASSWORD);
    save(&mut cx, window, &directory, "sign-in-filled");
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::message_placeholder("general"))
            .is_some()
    });
    linger(&mut cx, window, Duration::from_secs(2));
    save(&mut cx, window, &directory, "home");
    // The newest message is on screen, so looking at the window reads the channel to it.
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    linger(&mut cx, window, Duration::from_secs(2));
    assert_eq!(
        support::read_position(&io, &origin, &name, seeded.channel),
        seeded.newest,
        "the channel is read to the newest message on screen"
    );

    click_label(&mut cx, window, &tr::react_with("🚀"));
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::you_reacted_with("🚀"))
            .is_some()
    });
    save(&mut cx, window, &directory, "reacted");

    type_into(
        &mut cx,
        window,
        &tr::message_placeholder("general"),
        "Sent from the GPUI client",
    );
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    linger(&mut cx, window, Duration::from_secs(2));
    save(&mut cx, window, &directory, "sent");

    // The message just sent is the newest, the row over the message box.
    // One session for every check, so the checks do not run into the deployment's sign-in limit.
    let reader = support::signed_in(&io, &origin, &name);
    let newest = || support::newest_messages(&reader, seeded.channel, 2);
    let sent = newest()[0].clone();
    assert_eq!(sent.content, "Sent from the GPUI client");
    hover_newest(&mut cx, window, "general");
    click_label(&mut cx, window, &tr::edit_message());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::edit_message_label())
            .is_some()
    });
    save(&mut cx, window, &directory, "editing");
    cx.update_window(window, |_, window, cx| {
        window.input(", edited", cx);
        window.press("enter", cx);
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::edit_message_label())
            .is_none()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    assert_eq!(newest()[0].content, "Sent from the GPUI client, edited");
    save(&mut cx, window, &directory, "edited");

    hover_newest(&mut cx, window, "general");
    click_label(&mut cx, window, &tr::replies::reply());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::replies::cancel()).is_some()
    });
    save(&mut cx, window, &directory, "replying");
    type_into(
        &mut cx,
        window,
        &tr::message_placeholder("general"),
        "A reply from the GPUI client",
    );
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::replies::cancel()).is_none()
    });
    linger(&mut cx, window, Duration::from_secs(2));
    let reply = newest()[0].clone();
    assert_eq!(
        reply.reply_to,
        Some(sent.id),
        "the reply answers the message"
    );
    save(&mut cx, window, &directory, "replied");

    hover_newest(&mut cx, window, "general");
    click_label(&mut cx, window, &tr::more_message_actions());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::delete_message()).is_some()
    });
    save(&mut cx, window, &directory, "message-menu");
    click_label(&mut cx, window, &tr::delete_message());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::delete()).is_some()
    });
    save(&mut cx, window, &directory, "deleting");
    click_label(&mut cx, window, &tr::delete());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::delete()).is_none()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    assert_eq!(newest()[0].id, sent.id, "the reply is gone");
    save(&mut cx, window, &directory, "deleted");

    click_label(&mut cx, window, "random");
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::message_placeholder("random"))
            .is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "empty-channel");

    let profile = Profile {
        storage: storage.clone(),
        vault: Some(kept.clone()),
        page_origin: None,
    };
    let window = open(&mut cx, &io, profile);
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::sign_out()).is_some()
    });
    save(&mut cx, window, &directory, "reopened");

    click_label(&mut cx, window, &tr::sign_out());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::sign_in()).is_some()
    });
    save(&mut cx, window, &directory, "signed-out");
}

/// Answers yes to the age question `window` asks.
fn answer_yes(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::age_gate::question())
            .is_some()
    });
    click_label(cx, window, &tr::age_gate::yes());
}

/// Opens a window of the app over `profile`.
fn open(cx: &mut HeadlessAppContext, io: &Io, profile: Profile) -> AnyWindowHandle {
    cx.open_window(size(px(1100.), px(720.)), |window, cx| {
        let root = cx.new(|cx| Root::new(io.clone(), profile, window, cx));
        cx.new(|cx| base::Root::new(root, window, cx))
    })
    .unwrap()
    .into()
}

/// Saved sign-ins kept in memory, read by every window opened over it.
#[derive(Default)]
struct Kept(RefCell<Option<String>>);

impl VaultBackend for Kept {
    fn read(&self) -> LocalBoxFuture<'static, VaultRead> {
        let read = VaultRead::Ok(self.0.borrow().clone());
        Box::pin(async move { read })
    }

    fn write(&self, contents: String) -> LocalBoxFuture<'static, bool> {
        *self.0.borrow_mut() = Some(contents);
        Box::pin(async { true })
    }
}

/// A device with no secure storage.
struct Refusing;

impl VaultBackend for Refusing {
    fn read(&self) -> LocalBoxFuture<'static, VaultRead> {
        Box::pin(async { VaultRead::Unavailable })
    }

    fn write(&self, _: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(async { false })
    }
}

fn click_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    cx.update_window(window, |_, window, cx| {
        let element = window.find_by_label(label);
        click(window, &element, cx);
    })
    .unwrap();
}

/// Puts the pointer over the newest message of `channel`, the row just above its message box, so
/// its actions show.
fn hover_newest(cx: &mut HeadlessAppContext, window: AnyWindowHandle, channel: &str) {
    cx.update_window(window, |_, window, cx| {
        let composer = window
            .find_by_label(&tr::message_placeholder(channel))
            .bounds();
        let over = point(composer.center().x, composer.origin.y - px(40.));
        window.pointer_move(over, None, cx);
    })
    .unwrap();
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::more_message_actions())
            .is_some()
    });
}

/// Focuses the input labelled `label` and types `text` into it.
fn type_into(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, text: &str) {
    cx.update_window(window, |_, window, cx| {
        let input = window.find_by_label(label);
        click(window, &input, cx);
        window.input(text, cx);
    })
    .unwrap();
}

/// Clicks the middle of `element`, found by its label, since controls of one kind share their
/// element ids.
fn click(window: &mut Window, element: &ElementSnapshot, cx: &mut App) {
    let center = element.bounds().center();
    window.pointer_move(center, None, cx);
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

/// Runs the app, real time passing, until `done` holds of a rendered frame.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let ready = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .unwrap();
        if ready {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the screen did not settle"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs the app, real time passing, for `duration`: for what arrives with no sign to wait on.
fn linger(cx: &mut HeadlessAppContext, window: AnyWindowHandle, duration: Duration) {
    let started = Instant::now();
    settle(cx, window, |_| started.elapsed() >= duration);
}

fn save(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path, name: &str) {
    let image = cx.capture_screenshot(window).unwrap();
    let path = directory.join(format!("{name}.png"));
    image.save(&path).unwrap();
    println!("saved {}", path.display());
}
