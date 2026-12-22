//! Drives the app's screens headlessly against a running deployment and saves each as a PNG,
//! rendered by GPUI's offscreen renderer, so no window opens on the desktop:
//! `cargo run -p aspen_gpui --example screens -- http://127.0.0.1:18640 <directory>`.
//! Registers an account to sign in with, so the deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_core::i18n::tr;
use aspen_client_core::net::{MemoryStorage, Storage};
use aspen_client_io::{Io, Profile};
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use support::drive::{
    Kept, Refusing, answer_yes, click_channel, click_label, hover_newest, linger, open, press,
    save, settle, shows_box, type_into, type_into_box,
};

/// Checks the notice `id`, which replaced a screen with focus on it, has the focus: on nothing, a
/// screen reader would say none of what it says.
fn takes_focus(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: &'static str) {
    let focused = cx
        .update_window(window, |_, window, _| window.find(id).focused_itself())
        .unwrap();
    assert_eq!(focused, Some(true), "{id} has the focus");
}

/// Answers the age question with the button `tabs` presses of Tab reach.
fn answer_by_key(cx: &mut HeadlessAppContext, window: AnyWindowHandle, tabs: usize) {
    for _ in 0..tabs {
        press(cx, window, "tab");
    }
    cx.update_window(window, |_, window, cx| {
        window.key_down("enter", false, cx);
        window.key_up("enter", cx);
    })
    .unwrap();
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &name, &other);

    let mut cx = support::drive::app();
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
    // By the keyboard, so the button that goes with the answer had the focus.
    answer_by_key(&mut cx, window, 1);
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::age_gate::blocked()).is_some()
    });
    takes_focus(&mut cx, window, "age-refusal");
    save(&mut cx, window, &directory, "age-gate-refused");

    let window = refusing(&mut cx);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::age_gate::question())
            .is_some()
    });
    answer_by_key(&mut cx, window, 2);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::saved_sign_ins::continue_without_saving())
            .is_some()
    });
    takes_focus(&mut cx, window, "sign-ins-refused");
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
    settle(&mut cx, window, |window| shows_box(window, "general"));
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

    type_into_box(&mut cx, window, "general", "Sent from the GPUI client");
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
    type_into_box(&mut cx, window, "general", "A reply from the GPUI client");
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

    click_channel(&mut cx, window, "random");
    settle(&mut cx, window, |window| shows_box(window, "random"));
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "empty-channel");

    let profile = Profile {
        storage: storage.clone(),
        vault: Some(kept.clone()),
        page_origin: None,
    };
    let window = open(&mut cx, &io, profile);
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::settings::title()).is_some()
    });
    save(&mut cx, window, &directory, "reopened");

    click_label(&mut cx, window, &tr::settings::title());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::sign_out()).is_some()
    });
    click_label(&mut cx, window, &tr::sign_out());
    // The sign-in form's heading and its button are both named "Sign in".
    settle(&mut cx, window, |window| {
        !window.find_all_by_label(&tr::sign_in()).is_empty()
    });
    save(&mut cx, window, &directory, "signed-out");
}
