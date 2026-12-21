//! Measures a channel's foot beside the user bar headlessly against a running deployment: at rest
//! the top of the typing line over the message box and the top of the user bar at the sidebar's
//! foot are one line, at every zoom, message text size, and spacing the settings offer and at a
//! larger system text size; and with a reply, a file, the bar of a time to send at, or a second
//! line above or in the box, the composer alone grows, the user bar keeping its height, as the TypeScript client's
//! (`composer-foot-height`) does.
//! `cargo run -p aspen_gpui --example foot -- http://127.0.0.1:18760 <directory>`. The deployment
//! must allow registration without an invite. A development build only, since the address is
//! plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::UserPreferencesPatch;
use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{
    AccountValue, MESSAGE_SPACING, MESSAGE_SPACINGS, MESSAGE_TEXT_SIZE, MESSAGE_TEXT_SIZES,
    PreferenceStore,
};
use aspen_client_io::Io;
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use support::drive::{
    click, click_label, find_with_role, hover_newest, input, linger, message_row, paste, press,
    save, settle, shows_box, sign_in_at,
};

/// The system text sizes tried beside every setting: none, and a larger one, as GNOME's Large
/// Text sets.
const SYSTEM_TEXT_SIZES: [f32; 2] = [1., 1.25];

/// How far apart two tops may be and count as one line, in logical pixels: what adding the same
/// lengths in another order can leave.
const ONE_LINE: f32 = 0.01;

/// The deployment's default limit on a message's characters (`message_chars`), past which a paste
/// is attached as a file.
const MESSAGE_CHARS: usize = 10_000;

/// The tops of the typing line and the user bar, and the user bar's height.
#[derive(Debug, Clone, Copy)]
struct Foot {
    composer: f32,
    user_bar: f32,
    user_bar_height: f32,
}

/// The foot beside the user bar, where the window is wide enough at its zoom to show both.
fn foot(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Option<Foot> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let typing = window.try_find("typing")?.bounds();
        let user_bar = window.try_find("user-bar")?.bounds();
        Some(Foot {
            composer: f32::from(typing.top()),
            user_bar: f32::from(user_bar.top()),
            user_bar_height: f32::from(user_bar.size.height),
        })
    })
    .unwrap()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let owner_name = support::register(&io, &origin);
    let member_name = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &owner_name, &member_name);
    let me = support::signed_in(&io, &origin, &member_name);

    let mut cx = support::drive::app();
    // Wide enough at the largest zoom for the channel list and the conversation side by side.
    let window = sign_in_at(
        &mut cx,
        &io,
        &origin,
        &member_name,
        size(px(2600.), px(1600.)),
    );
    settle(&mut cx, window, |window| shows_box(window, "general"));
    linger(&mut cx, window, Duration::from_secs(1));

    let row_height = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            message_row(window, seeded.newest).map(|row| row.bounds().size.height)
        })
        .unwrap()
    };
    let mut checked = 0;
    let mut apart = Vec::new();
    for size in MESSAGE_TEXT_SIZES {
        for spacing in MESSAGE_SPACINGS {
            // Written as from another device; the newest message's row is drawn afresh at it.
            let before = row_height(&mut cx);
            block_on(me.call(operations::update_preferences(
                &"@me".to_owned(),
                &UserPreferencesPatch(PreferenceStore::patch(&[
                    AccountValue::new(&MESSAGE_TEXT_SIZE, &size),
                    AccountValue::new(&MESSAGE_SPACING, &spacing),
                ])),
            )))
            .expect("writing a preference");
            // Each differs from the one before in the height of a line.
            let started = Instant::now();
            while row_height(&mut cx) == before {
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "the message text size {size} and spacing {spacing} were never drawn"
                );
                linger(&mut cx, window, Duration::from_millis(100));
            }
            for system in SYSTEM_TEXT_SIZES {
                cx.update(|cx| aspen_gpui::system_text_size::set(system, cx));
                for zoom in aspen_gpui::zoom::STEPS {
                    cx.update_window(window, |_, window, cx| {
                        aspen_gpui::zoom::set(zoom, window, cx);
                    })
                    .unwrap();
                    linger(&mut cx, window, Duration::from_millis(50));
                    let setting = format!(
                        "message text {size}, spacing {spacing}, system text {system}, zoom {zoom}"
                    );
                    let Some(at) = foot(&mut cx, window) else {
                        apart.push(format!("{setting}: the user bar or the composer not shown"));
                        continue;
                    };
                    if (at.composer - at.user_bar).abs() > ONE_LINE {
                        if apart.is_empty() {
                            save(&mut cx, window, &directory, "apart");
                        }
                        apart.push(format!(
                            "{setting}: the composer's top at {}, the user bar's at {}",
                            at.composer, at.user_bar
                        ));
                    }
                    checked += 1;
                }
            }
        }
    }
    assert!(
        apart.is_empty(),
        "at rest the tops part in {} of {checked} settings:\n{}",
        apart.len(),
        apart.join("\n")
    );
    println!("the tops meet at rest in {checked} settings");
    cx.update(|cx| aspen_gpui::system_text_size::set(1., cx));
    cx.update_window(window, |_, window, cx| {
        aspen_gpui::zoom::set(1., window, cx)
    })
    .unwrap();
    block_on(me.call(operations::update_preferences(
        &"@me".to_owned(),
        &UserPreferencesPatch(PreferenceStore::patch(&[
            AccountValue::new(&MESSAGE_TEXT_SIZE, &16),
            AccountValue::new(&MESSAGE_SPACING, &1.),
        ])),
    )))
    .expect("writing a preference");
    linger(&mut cx, window, Duration::from_secs(1));
    let rest = foot(&mut cx, window).expect("the foot beside the user bar");
    save(&mut cx, window, &directory, "rest");

    // What stands above the box, or a second line in it, makes the composer taller and leaves the
    // user bar as it was.
    let grown = |cx: &mut HeadlessAppContext, what: &str| {
        linger(cx, window, Duration::from_millis(300));
        let at = foot(cx, window).expect("the foot beside the user bar");
        save(cx, window, &directory, what);
        assert!(
            at.composer < rest.composer - 1.,
            "with {what} the composer's top stayed at {}",
            at.composer
        );
        assert!(
            (at.user_bar - rest.user_bar).abs() <= ONE_LINE
                && (at.user_bar_height - rest.user_bar_height).abs() <= ONE_LINE,
            "with {what} the user bar moved from {rest:?} to {at:?}"
        );
    };
    hover_newest(&mut cx, window, "general");
    click_label(&mut cx, window, &tr::replies::reply());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::replies::cancel()).is_some()
    });
    grown(&mut cx, "a reply");
    press(&mut cx, window, "escape");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::replies::cancel()).is_none()
    });

    input(&mut cx, window, "One line");
    press(&mut cx, window, "shift-enter");
    input(&mut cx, window, "and another");
    grown(&mut cx, "a second line");
    press(&mut cx, window, "ctrl-a");
    press(&mut cx, window, "backspace");

    click_label(&mut cx, window, &tr::scheduled::open());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::when()).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let set = find_with_role(window, &tr::scheduled::set_time(), Role::Button);
        click(window, &set, cx);
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::cancel()).is_some()
    });
    grown(&mut cx, "the schedule bar");
    click_label(&mut cx, window, &tr::scheduled::cancel());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::scheduled::cancel()).is_none()
    });

    // Pasted past the limit, text is attached as a file, which waits in the tray above the box.
    paste(&mut cx, window, &"a".repeat(MESSAGE_CHARS + 1));
    grown(&mut cx, "a file");
}
