//! Drives the message box headlessly against a running deployment, saving each state as a PNG
//! and checking what the deployment holds after each send:
//! `cargo run -p aspen_gpui --example composer -- http://127.0.0.1:18760 <directory>`.
//! The window is a member who does not own the community, so the channel's mana binds them; the
//! owner types beside them from a session of their own. The deployment must allow registration
//! without an invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{MemoryStorage, Spawn};
use aspen_client_core::sync::{Status, Sync};
use aspen_client_io::Io;
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use support::drive::{click_label, hover_newest, linger, save, settle, sign_in, type_into};

/// The deployment's default limit on a message's characters (`message_chars`).
const MESSAGE_CHARS: usize = 10_000;

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let owner_name = support::register(&io, &origin);
    let member_name = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &owner_name, &member_name);
    // One owner session for every check and for typing, so the drive keeps under the
    // deployment's sign-in limit.
    let owner = support::signed_in(&io, &origin, &owner_name);
    let owner_id = owner.session().expect("signed in").user_id;
    let newest = |count| support::newest_messages(&owner, seeded.channel, count);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &member_name);
    let general = tr::message_placeholder("general");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&general).is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "box");
    let screen = Screen {
        label: general.clone(),
    };

    // Someone else typing is named on the line above the box, and gone once they stop.
    let executor = cx.foreground_executor().clone();
    let spawn: Spawn = Rc::new(move |future| executor.spawn(future).detach());
    let typist = Sync::new(
        owner.clone(),
        Rc::new(io.clone()),
        Rc::new(io.clone()),
        spawn,
        Rc::new(MemoryStorage::default()),
    )
    .expect("the deployment has an event stream");
    typist.start();
    settle(&mut cx, window, |_| typist.status() == Status::Live);
    typist.note_typing(seeded.channel);
    settle(&mut cx, window, |window| typing_line(window, &owner_name));
    save(&mut cx, window, &directory, "typing");
    typist.stop_typing(seeded.channel);
    settle(&mut cx, window, |window| !typing_line(window, &owner_name));
    drop(typist);

    // "@" and the start of a name offers the member; Enter takes them as a tag of their id.
    let start: String = owner_name.chars().take(7).collect();
    type_into(&mut cx, window, &general, &format!("@{start}"));
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::tagging::suggestions())
            .is_some()
    });
    save(&mut cx, window, &directory, "tag-suggestions");
    press(&mut cx, window, "enter");
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::tagging::suggestions())
            .is_none()
    });
    assert_eq!(screen.value(&mut cx, window), format!("@{owner_name} "));
    input(&mut cx, window, "hello");
    save(&mut cx, window, &directory, "tag-picked");
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    assert_eq!(newest(1)[0].content, format!("<@{}> hello", owner_id.0));

    // An emoticon followed by a space becomes its emoji; Backspace straight after takes it back,
    // and one left at the end is converted as the message is sent.
    input(&mut cx, window, "nice :) ");
    assert_eq!(screen.value(&mut cx, window), "nice 🙂 ");
    save(&mut cx, window, &directory, "emoticon");
    press(&mut cx, window, "backspace");
    assert_eq!(screen.value(&mut cx, window), "nice :) ");
    save(&mut cx, window, &directory, "emoticon-taken-back");
    input(&mut cx, window, "and :D");
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    assert_eq!(newest(1)[0].content, "nice :) and 😃");

    // Near the limit the box counts what is left; past it, it says by how much and will not send.
    paste(&mut cx, window, &"a".repeat(MESSAGE_CHARS - 10));
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "length-near");
    // Typed, not pasted: pasted text that would carry the message past the limit is attached as
    // a file instead (the uploads driver's part).
    input(&mut cx, window, &"b".repeat(25));
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "length-over");
    let disabled = cx
        .update_window(window, |_, window, _| {
            window.find_by_label(&tr::send()).disabled()
        })
        .unwrap();
    assert_eq!(disabled, Some(true), "Send is off past the limit");
    press(&mut cx, window, "enter");
    linger(&mut cx, window, Duration::from_millis(500));
    assert_eq!(
        newest(1)[0].content,
        "nice :) and 😃",
        "nothing past the limit is sent"
    );
    clear(&mut cx, window, &general);

    // What is written stays with its channel while another is open.
    input(&mut cx, window, "A draft to come back to");
    linger(&mut cx, window, Duration::from_secs(1));
    click_label(&mut cx, window, "random");
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::message_placeholder("random"))
            .is_some()
    });
    click_label(&mut cx, window, "general");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&general).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    assert_eq!(screen.value(&mut cx, window), "A draft to come back to");
    save(&mut cx, window, &directory, "draft-kept");
    clear(&mut cx, window, &general);

    // Replying shows what is answered above the box; Escape puts it away.
    hover_newest(&mut cx, window, "general");
    click_label(&mut cx, window, &tr::replies::reply());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::replies::cancel()).is_some()
    });
    save(&mut cx, window, &directory, "replying");
    press(&mut cx, window, "escape");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::replies::cancel()).is_none()
    });

    // Scrolled a screen or more back, a pill brings the newest back.
    cx.update_window(window, |_, window, cx| {
        let composer = window.find_by_label(&general).bounds();
        let over = point(composer.center().x, composer.origin.y - px(200.));
        window.dispatch_event(
            ScrollEvent {
                position: over,
                delta: ScrollDelta::Pixels(point(px(0.), px(2400.))),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::jump_to_latest()).is_some()
    });
    save(&mut cx, window, &directory, "jump-to-latest");
    click_label(&mut cx, window, &tr::jump_to_latest());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::jump_to_latest()).is_none()
    });
    save(&mut cx, window, &directory, "jumped");

    // A small pool spent shows the bar; a message it cannot cover waits in the queue.
    let settings = serde_json::from_value(json!({ "manaMax": 200, "manaRecharge": 1 })).unwrap();
    block_on(owner.call(operations::update_channel(&seeded.channel, &settings)))
        .expect("setting the channel's mana");
    let spending = "m".repeat(90);
    for _ in 0..2 {
        paste(&mut cx, window, &spending);
        press(&mut cx, window, "enter");
        screen.wait_empty(&mut cx, window);
    }
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::mana::label()).is_some()
    });
    save(&mut cx, window, &directory, "mana");
    let sent = newest(1)[0].id;
    paste(&mut cx, window, &spending);
    press(&mut cx, window, "enter");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::held::cancel()).is_some()
    });
    save(&mut cx, window, &directory, "held");
    click_label(&mut cx, window, &tr::mana::top_senders());
    settle(&mut cx, window, |window| {
        window.find_all_by_label(&tr::mana::top_senders()).len() > 1
    });
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "top-senders");
    press(&mut cx, window, "escape");
    settle(&mut cx, window, |window| {
        window.find_all_by_label(&tr::mana::top_senders()).len() == 1
    });
    click_label(&mut cx, window, &tr::held::cancel());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::held::cancel()).is_none()
    });
    save(&mut cx, window, &directory, "held-cancelled");
    linger(&mut cx, window, Duration::from_secs(1));
    assert_eq!(
        newest(1)[0].id,
        sent,
        "the cancelled message was never posted"
    );
}

/// The message box of one channel.
struct Screen {
    label: String,
}

impl Screen {
    fn value(&self, cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> String {
        settle(cx, window, |_| true);
        cx.update_window(window, |_, window, _| {
            window
                .find_by_label(&self.label)
                .value()
                .unwrap_or_default()
                .to_owned()
        })
        .unwrap()
    }

    /// Waits for the box to empty, which it does once the deployment takes the message.
    fn wait_empty(&self, cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        settle(cx, window, |window| {
            window
                .find_by_label(&self.label)
                .value()
                .is_none_or(str::is_empty)
        });
    }
}

/// Whether the line above the box names `name` as typing.
fn typing_line(window: &mut Window, name: &str) -> bool {
    window
        .find_all_by_role(Role::Label)
        .iter()
        .any(|line| line.label().is_some_and(|said| said.contains(name)))
}

fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
}

/// Types `text` where the focus is, a key at a time. Each is its own update, as each is from the
/// platform, so the box is told of each edit before the next: what an emoticon becomes depends on
/// the one character just typed.
fn input(cx: &mut HeadlessAppContext, window: AnyWindowHandle, text: &str) {
    for character in text.chars() {
        cx.update_window(window, |_, window, cx| {
            window.input(&character.to_string(), cx)
        })
        .unwrap();
    }
}

/// Pastes `text` where the focus is: one edit, as long text reaches the box.
fn paste(cx: &mut HeadlessAppContext, window: AnyWindowHandle, text: &str) {
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned())));
    press(cx, window, "ctrl-v");
}

/// Empties the box labelled `label`, focusing it first: opening a channel leaves the focus where
/// it was, as the TypeScript client does.
fn clear(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    click_label(cx, window, label);
    press(cx, window, "ctrl-a");
    press(cx, window, "backspace");
}
