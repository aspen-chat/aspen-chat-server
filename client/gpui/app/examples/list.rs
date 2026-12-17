//! Drives the message list headlessly against a running deployment: reading a long channel back
//! a page at a time, what is in view holding still as pages and pictures arrive above it, newer
//! pages read on scrolling down again, a reply's line jumping to what it answers, the view
//! keeping its bottom edge as the message box grows, moving through the rows by keyboard, a
//! message being edited offering no menu, the rows following the reader's message text size
//! and spacing, and the rows mirrored right to left. Saves a screen of each state:
//! `cargo run -p aspen_gpui --example list -- http://127.0.0.1:19500 <directory>`. The deployment
//! must allow registration without an invite.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::UserPreferencesPatch;
use aspen_client_api::operations;
use aspen_client_api::operations::CreateMessageAnswer;
use aspen_client_api::operations::ListUserCommunitiesQuery;
use aspen_client_core::i18n::MIRRORED;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_core::preferences::{
    AccountValue, LANGUAGE, MESSAGE_SPACING, MESSAGE_TEXT_SIZE, PreferenceStore,
};
use aspen_client_io::Io;
use aspen_wire::{ChannelId, MessageId};
use futures::executor::block_on;
use gpui_kit::base::LayoutDirection;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use image::ImageFormat;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use support::drive::{click_box, in_scope, linger, press, save, settle, shows_box, sign_in};

/// How many messages the channel holds: past the store's window of 300, so reading back to the
/// first drops the newest and reading down again must read them anew.
const MESSAGES: usize = 330;
/// How many of the oldest messages are given pictures (`seed_history`).
const WITH_PICTURES: usize = 220;

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &name, &other);
    let history = seed_history(&io, &origin, &name, seeded.channel);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &name);
    settle(&mut cx, window, |window| shows_box(window, "general"));
    awaited(
        &mut cx,
        window,
        &directory,
        "the newest message",
        |window| row_bounds(window, history.newest).is_some(),
    );
    linger(&mut cx, window, Duration::from_secs(1));
    shot(&mut cx, window, &directory, "latest");

    // Reading back: whenever the wheel rests, nothing in view moves while pages and pictures
    // land above it, and the wheel goes on until the channel's first message.
    let mut steps = 0;
    while row_bounds_in_view(&mut cx, window, history.first).is_none() {
        wheel(&mut cx, window, 500.);
        let still = topmost_in_view(&mut cx, window).expect("a message in view");
        linger(&mut cx, window, Duration::from_millis(400));
        let after = row_top(&mut cx, window, still.0);
        assert_eq!(
            after,
            Some(still.1),
            "the message at the top of the view held still while the list read and drew"
        );
        steps += 1;
        if steps == 3 {
            shot(&mut cx, window, &directory, "reading-back");
        }
        if steps == 400 {
            shot(&mut cx, window, &directory, "stuck");
            panic!(
                "the first message never came; at the top {:?}",
                topmost_in_view(&mut cx, window)
            );
        }
    }
    shot(&mut cx, window, &directory, "first-message");
    // The store's window holds 300 at most: the newest went as the oldest came, and the pill
    // offers the latest.
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::jump_to_latest()).is_some()
    });

    // Reading down again reads the newer pages without the pill, until the newest.
    let mut steps = 0;
    while row_bounds_in_view(&mut cx, window, history.newest).is_none() {
        wheel(&mut cx, window, -500.);
        let still = topmost_in_view(&mut cx, window).expect("a message in view");
        linger(&mut cx, window, Duration::from_millis(400));
        let after = row_top(&mut cx, window, still.0);
        if after != Some(still.1) {
            shot(&mut cx, window, &directory, "stuck");
            eprintln!(
                "was {:?} at {:?}; now at the top {:?}",
                still.0,
                still.1,
                topmost_in_view(&mut cx, window)
            );
        }
        assert_eq!(
            after,
            Some(still.1),
            "the message at the top of the view held still as newer pages came below"
        );
        steps += 1;
        assert!(
            steps < 400,
            "scrolling down never reached the newest message"
        );
    }
    shot(&mut cx, window, &directory, "read-down-to-latest");

    // A reply's line brings what it answers to the middle of the view.
    settle(&mut cx, window, |window| {
        row_bounds(window, history.reply).is_some()
    });
    wheel(&mut cx, window, 0.);
    let line = cx
        .update_window(window, |_, window, _| {
            window
                .find_all(SharedString::from("reply-original"))
                .into_iter()
                .rfind(|line| line.path().iter().any(|id| *id == row_id(history.reply)))
                .map(|line| line.bounds())
        })
        .unwrap()
        .expect("the reply's line is drawn");
    cx.update_window(window, |_, window, cx| {
        let at = line.center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        row_bounds(window, history.replied).is_some_and(|row| {
            let view = list_bounds(window);
            (row.center().y - view.center().y).abs() < px(2.)
                || (row.size.height > view.size.height && row.top() == view.top())
        })
    });
    linger(&mut cx, window, Duration::from_millis(500));
    shot(&mut cx, window, &directory, "jumped-to-original");

    // Scrolled back, a growing draft takes height from the list, which keeps its bottom edge:
    // what stood just above the message box stays just above it.
    wheel(&mut cx, window, 300.);
    let (lowest, gap) = cx
        .update_window(window, |_, window, _| {
            let view = list_bounds(window);
            let lowest = message_rows(window)
                .into_iter()
                .filter(|(_, row)| row.bottom() <= view.bottom())
                .max_by(|a, b| a.1.bottom().partial_cmp(&b.1.bottom()).unwrap())
                .expect("a message wholly in view");
            (lowest.0, view.bottom() - lowest.1.bottom())
        })
        .unwrap();
    click_box(&mut cx, window, "general");
    for _ in 0..4 {
        cx.update_window(window, |_, window, cx| window.input("a line", cx))
            .unwrap();
        press(&mut cx, window, "shift-enter");
    }
    linger(&mut cx, window, Duration::from_millis(300));
    cx.update_window(window, |_, window, _| {
        let view = list_bounds(window);
        let row = row_bounds(window, lowest).expect("the row is still drawn");
        assert!(
            (view.bottom() - row.bottom() - gap).abs() < px(1.),
            "the row above the message box kept its place above it as the box grew"
        );
    })
    .unwrap();
    shot(&mut cx, window, &directory, "draft-grew");

    // Shift+Tab back from the message box reaches the newest row drawn at the last of its
    // actions, though they were not drawn, through the button standing in for them; on back
    // through them is the row itself, which is then the list's one stop of the Tab key.
    let newest_drawn = cx
        .update_window(window, |_, window, _| {
            message_rows(window)
                .into_iter()
                .max_by(|a, b| a.1.top().partial_cmp(&b.1.top()).unwrap())
                .map(|(id, _)| id)
        })
        .unwrap()
        .expect("a row is drawn");
    cx.update_window(window, |_, window, _| {
        assert!(
            !actions_of(window, newest_drawn),
            "the newest row's actions are not drawn before the keyboard reaches them"
        );
    })
    .unwrap();
    let mut presses = 0;
    let reached = loop {
        press(&mut cx, window, "shift-tab");
        settle(&mut cx, window, |_| true);
        if let Some(reached) = cx
            .update_window(window, |_, window, _| focused_in_row(window))
            .unwrap()
        {
            break reached;
        }
        presses += 1;
        assert!(presses < 20, "Shift+Tab never reached a row");
    };
    assert_eq!(
        reached,
        (newest_drawn, Some(tr::more_message_actions())),
        "Shift+Tab into the newest row reached the last of its actions"
    );
    shot(&mut cx, window, &directory, "shift-tab-last-action");
    let mut presses = 0;
    let stop = loop {
        press(&mut cx, window, "shift-tab");
        settle(&mut cx, window, |_| true);
        if let Some(row) = cx
            .update_window(window, |_, window, _| focused_row_itself(window))
            .unwrap()
        {
            break row;
        }
        presses += 1;
        assert!(presses < 20, "Shift+Tab never reached the row itself");
    };
    assert_eq!(
        stop, newest_drawn,
        "Shift+Tab went back through the row to it"
    );
    awaited(
        &mut cx,
        window,
        &directory,
        "the focused row's actions, and the row wholly in view",
        |window| {
            let view = list_bounds(window);
            actions_of(window, stop)
                && row_bounds(window, stop)
                    .is_some_and(|row| row.top() >= view.top() && row.bottom() <= view.bottom())
        },
    );
    shot(&mut cx, window, &directory, "row-focused");

    // Up and Down move between rows, Home and End to the first and last the window holds.
    let order = cx
        .update_window(window, |_, window, _| {
            let mut rows = message_rows(window);
            rows.sort_by(|a, b| a.1.top().partial_cmp(&b.1.top()).unwrap());
            rows.into_iter().map(|(id, _)| id).collect::<Vec<_>>()
        })
        .unwrap();
    let at = order.iter().position(|id| *id == stop).unwrap();
    press(&mut cx, window, "up");
    awaited(
        &mut cx,
        window,
        &directory,
        "the row above focused",
        |window| focused_row_in(window) == Some(order[at - 1]),
    );
    press(&mut cx, window, "down");
    awaited(
        &mut cx,
        window,
        &directory,
        "the row below focused",
        |window| focused_row_in(window) == Some(stop),
    );
    // Tab on from the row above, through its actions, reaches the first of the stop's, which
    // were put away as focus left it; Shift+Tab from there goes back to the row itself.
    press(&mut cx, window, "up");
    awaited(
        &mut cx,
        window,
        &directory,
        "the row above focused again",
        |window| focused_row_in(window) == Some(order[at - 1]) && !actions_of(window, stop),
    );
    let mut presses = 0;
    let reached = loop {
        press(&mut cx, window, "tab");
        settle(&mut cx, window, |_| true);
        let reached = cx
            .update_window(window, |_, window, _| focused_in_row(window))
            .unwrap();
        if reached.as_ref().is_some_and(|(row, _)| *row == stop) {
            break reached;
        }
        presses += 1;
        assert!(presses < 20, "Tab never reached the row below");
    };
    assert_eq!(
        reached,
        Some((stop, Some(tr::add_reaction()))),
        "Tab into a row reached the first of its actions"
    );
    shot(&mut cx, window, &directory, "tab-first-action");
    press(&mut cx, window, "shift-tab");
    awaited(
        &mut cx,
        window,
        &directory,
        "the row itself focused from its first action",
        |window| focused_row_itself(window) == Some(stop),
    );
    press(&mut cx, window, "home");
    awaited(
        &mut cx,
        window,
        &directory,
        "the window's first row focused",
        |window| {
            focused_row_in(window).is_some_and(|row| {
                row_bounds(window, row).is_some_and(|bounds| {
                    let view = list_bounds(window);
                    bounds.top() >= view.top() - px(1.) && bounds.top() < view.bottom()
                })
            }) && focused_row_in(window) != Some(stop)
        },
    );
    shot(&mut cx, window, &directory, "home");
    // End goes to the last row the window holds. Home read older pages, which let the newest
    // go, and End reads newer ones again, so End pressed again reaches the newest message.
    let mut presses = 0;
    loop {
        press(&mut cx, window, "end");
        linger(&mut cx, window, Duration::from_secs(1));
        let focused = cx
            .update_window(window, |_, window, _| focused_row_in(window))
            .unwrap();
        if focused == Some(history.newest) {
            break;
        }
        assert!(focused.is_some(), "End focused a row of the window");
        presses += 1;
        assert!(presses < 10, "End never reached the newest message");
    }

    // Shift+F10 opens the focused row's menu.
    press(&mut cx, window, "shift-f10");
    awaited(&mut cx, window, &directory, "the row's menu", |window| {
        !window.find_all_by_role(Role::Menu).is_empty()
    });
    shot(&mut cx, window, &directory, "row-menu");
    press(&mut cx, window, "escape");
    awaited(&mut cx, window, &directory, "the menu closed", |window| {
        window.find_all_by_role(Role::Menu).is_empty()
    });

    // What an action opened gives focus back to its button as it closes, though the pointer
    // left the row meanwhile and its actions were put away.
    let opener = cx
        .update_window(window, |_, window, cx| {
            let row = row_bounds(window, history.newest).expect("the newest row is drawn");
            window.pointer_move(row.center(), None, cx);
            window.render_frame(cx);
            let react = window
                .find_all_by_label(&tr::add_reaction())
                .into_iter()
                .find(|button| button.path().contains(&row_id(history.newest)))
                .expect("the newest row offers Add reaction under the pointer");
            support::drive::click(window, &react, cx);
            react.bounds()
        })
        .unwrap();
    awaited(
        &mut cx,
        window,
        &directory,
        "the reaction picker",
        |window| !window.find_all_by_role(Role::Dialog).is_empty(),
    );
    cx.update_window(window, |_, window, cx| {
        let away = list_bounds(window).origin - point(px(40.), px(0.));
        window.pointer_move(away, None, cx);
    })
    .unwrap();
    awaited(
        &mut cx,
        window,
        &directory,
        "the newest row's actions put away while the picker is open",
        |window| !actions_of(window, history.newest),
    );
    press(&mut cx, window, "escape");
    awaited(&mut cx, window, &directory, "the picker closed", |window| {
        window.find_all_by_role(Role::Dialog).is_empty()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    cx.update_window(window, |_, window, _| {
        let holding = window
            .elements()
            .into_iter()
            .filter(|element| element.try_focused().ok().flatten() == Some(true))
            .map(|element| format!("{:?} {:?}", element.path(), element.label()))
            .collect::<Vec<_>>();
        assert_eq!(
            focused_in_row(window),
            Some((history.newest, Some(tr::add_reaction()))),
            "focus went back to the button that opened the picker; it is on {holding:?}"
        );
    })
    .unwrap();
    cx.update_window(window, |_, window, _| {
        let react = window
            .find_all_by_label(&tr::add_reaction())
            .into_iter()
            .find(|button| button.path().contains(&row_id(history.newest)))
            .expect("the button that opened the picker is drawn again");
        assert_eq!(react.bounds(), opener, "the button is where it was");
    })
    .unwrap();
    shot(&mut cx, window, &directory, "focus-returned");

    // A message being edited offers no menu.
    awaited(
        &mut cx,
        window,
        &directory,
        "the newest row's actions",
        |window| actions_of(window, history.newest),
    );
    cx.update_window(window, |_, window, cx| {
        let edit = window
            .find_all_by_label(&tr::edit_message())
            .into_iter()
            .find(|button| button.path().contains(&row_id(history.newest)))
            .expect("the newest row offers Edit");
        support::drive::click(window, &edit, cx);
    })
    .unwrap();
    awaited(&mut cx, window, &directory, "the editor", |window| {
        window
            .try_find_by_label(&tr::edit_message_label())
            .is_some()
    });
    press(&mut cx, window, "shift-f10");
    linger(&mut cx, window, Duration::from_millis(300));
    cx.update_window(window, |_, window, _| {
        assert!(
            window.find_all_by_role(Role::Menu).is_empty(),
            "a message being edited opened its menu"
        );
    })
    .unwrap();
    shot(&mut cx, window, &directory, "editing-no-menu");

    // The reader's message text size and spacing, each written from another device: the rows are
    // drawn afresh at it, the edit field with them, and the list keeps its place.
    let me = support::signed_in(&io, &origin, &name);
    let write = |value: AccountValue| {
        block_on(me.call(operations::update_preferences(
            &"@me".to_owned(),
            &UserPreferencesPatch(PreferenceStore::patch(&[value])),
        )))
        .expect("writing a preference");
    };
    let height = |cx: &mut HeadlessAppContext, message: MessageId| {
        cx.update_window(window, |_, window, _| {
            row_bounds(window, message).map(|row| row.size.height)
        })
        .unwrap()
    };
    let before = height(&mut cx, history.newest).expect("the newest row is drawn");
    write(AccountValue::new(&MESSAGE_TEXT_SIZE, &24));
    awaited(
        &mut cx,
        window,
        &directory,
        "the newest row at the larger size",
        |window| row_bounds(window, history.newest).is_some_and(|row| row.size.height > before),
    );
    linger(&mut cx, window, Duration::from_millis(300));
    cx.update_window(window, |_, window, _| {
        let view = list_bounds(window);
        let row = row_bounds(window, history.newest).expect("the newest row is drawn");
        assert!(
            row.bottom() <= view.bottom() + px(1.) && row.bottom() > view.bottom() - px(48.),
            "the newest row kept to the foot of the list: {row:?} in {view:?}"
        );
    })
    .unwrap();
    shot(&mut cx, window, &directory, "text-size-24");

    press(&mut cx, window, "escape");
    awaited(&mut cx, window, &directory, "the editor closed", |window| {
        window
            .try_find_by_label(&tr::edit_message_label())
            .is_none()
    });
    wheel(&mut cx, window, 1200.);
    linger(&mut cx, window, Duration::from_millis(400));
    let (held, row) = row_at_top(&mut cx, window).expect("a row at the top of the view");
    let view = cx
        .update_window(window, |_, window, _| list_bounds(window))
        .unwrap();
    let into_row = (view.top() - row.top()) / row.size.height;
    write(AccountValue::new(&MESSAGE_SPACING, &1.4));
    awaited(
        &mut cx,
        window,
        &directory,
        "the row at the top spaced wider",
        |window| row_bounds(window, held).is_some_and(|wider| wider.size.height > row.size.height),
    );
    linger(&mut cx, window, Duration::from_millis(300));
    // The row keeps the share of it above the view, and the view then keeps its bottom edge as
    // the message box below it grows with the spacing.
    cx.update_window(window, |_, window, _| {
        let wider = row_bounds(window, held).expect("the row at the top is drawn");
        let now = list_bounds(window);
        let expected = into_row * wider.size.height + (view.size.height - now.size.height);
        let above = now.top() - wider.top();
        assert!(
            (above - expected).abs() <= px(1.),
            "the row at the top kept its place as the spacing changed: {above:?} of it above \
             the view, {expected:?} expected ({row:?} in {view:?}, then {wider:?} in {now:?})"
        );
    })
    .unwrap();
    shot(&mut cx, window, &directory, "spacing-wider");

    right_to_left(
        &mut cx,
        window,
        &io,
        &origin,
        &me,
        seeded.channel,
        &directory,
    );
}

/// Right to left (`ar-XB`) at the normal size and spacing, written from another device: the rows
/// start from the right edge, among them a newcomer's notice, a reply's line, and a message
/// waiting for its file under the newest, its text a quote.
fn right_to_left(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    io: &Io,
    origin: &str,
    me: &Client,
    channel: ChannelId,
    directory: &Path,
) {
    for value in [
        AccountValue::new(&MESSAGE_TEXT_SIZE, &16),
        AccountValue::new(&MESSAGE_SPACING, &1.),
        AccountValue::new(&LANGUAGE, &MIRRORED.to_owned()),
    ] {
        block_on(me.call(operations::update_preferences(
            &"@me".to_owned(),
            &UserPreferencesPatch(PreferenceStore::patch(&[value])),
        )))
        .expect("writing a preference");
    }
    let started = Instant::now();
    while !cx.update(|cx| LayoutDirection::global(cx).is_rtl()) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the layout never turned right to left"
        );
        linger(cx, window, Duration::from_millis(50));
    }

    let [community] = block_on(me.call(operations::list_user_communities(
        &"@me".to_owned(),
        &ListUserCommunitiesQuery { include: None },
    )))
    .expect("reading the reader's communities")
    .data
    .try_into()
    .expect("the reader is in the seeded community alone");
    let newcomer = support::register(io, origin);
    let invite = block_on(me.call(operations::create_invite(
        &community.id,
        &serde_json::from_value(json!({})).unwrap(),
    )))
    .expect("inviting");
    block_on(
        support::signed_in(io, origin, &newcomer).call(operations::join_community(
            &community.id,
            &serde_json::from_value(json!({ "inviteCode": invite.code })).unwrap(),
        )),
    )
    .expect("joining");
    let reserved = block_on(
        me.call(operations::init_attachment_upload(
            &serde_json::from_value(json!({
                "byteSize": 1024,
                "fileName": "waiting.bin",
                "mimeType": "application/octet-stream",
            }))
            .unwrap(),
        )),
    )
    .expect("reserving a file");
    match block_on(
        me.call(operations::create_message(
            &channel,
            &serde_json::from_value(json!({
                "content": "> A quote waiting for its file",
                "attachments": [reserved.id],
                "mayHold": true,
                "awaitUploads": true,
            }))
            .unwrap(),
        )),
    )
    .expect("sending while the file uploads")
    {
        CreateMessageAnswer::Status202(_) => {}
        CreateMessageAnswer::Status201(_) => panic!("a message awaiting its file was posted"),
    }

    let notice = tr::profile::show(&newcomer);
    let delete = tr::pending::delete();
    let mut steps = 0;
    while cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            in_scope(window, "messages", &notice).is_none()
                || window.try_find_by_label(&delete).is_none()
        })
        .unwrap()
    {
        wheel(cx, window, -2000.);
        linger(cx, window, Duration::from_millis(200));
        steps += 1;
        if steps == 100 {
            shot(cx, window, directory, "stuck");
            panic!("the newcomer's notice and the waiting message never showed at the latest");
        }
    }
    linger(cx, window, Duration::from_millis(500));
    cx.update_window(window, |_, window, _| {
        let middle = list_bounds(window).center().x;
        let replying = tr::replies::replying_to();
        let reply = window
            .find_all_by_role(Role::Button)
            .into_iter()
            .find(|button| {
                button
                    .label()
                    .is_some_and(|label| label.starts_with(&replying))
            })
            .expect("the reply's line");
        let notice = in_scope(window, "messages", &notice).expect("the newcomer's notice");
        let delete = window.find_all_by_label(&delete);
        assert!(!delete.is_empty(), "the waiting message's Delete");
        for (what, element) in [
            ("the newcomer's notice", &notice),
            ("the reply's line", &reply),
        ]
        .into_iter()
        .chain(
            delete
                .iter()
                .map(|delete| ("the waiting message's Delete", delete)),
        ) {
            let at = element.bounds().center().x;
            assert!(
                at > middle,
                "{what} starts from the right: its middle at {at:?}, the list's at {middle:?}"
            );
        }
    })
    .unwrap();
    shot(cx, window, directory, "right-to-left");
}

/// The row the top edge of the view falls in, and its bounds.
fn row_at_top(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
) -> Option<(MessageId, Bounds<Pixels>)> {
    settle(cx, window, |_| true);
    cx.update_window(window, |_, window, _| {
        let view = list_bounds(window);
        message_rows(window)
            .into_iter()
            .find(|(_, row)| row.top() <= view.top() && row.bottom() > view.top())
    })
    .unwrap()
}

/// The message row that has focus itself, not a control inside it.
fn focused_row_in(window: &Window) -> Option<MessageId> {
    window
        .elements()
        .into_iter()
        .filter_map(|element| Some((row_message(element.path().last()?)?, element)))
        .find(|(_, row)| row.focused() == Some(true))
        .map(|(message, _)| message)
}

/// The row focus is on itself, rather than on a control inside it: no element observed within
/// the row holds focus.
fn focused_row_itself(window: &Window) -> Option<MessageId> {
    let holding: Vec<Vec<ElementId>> = window
        .elements()
        .into_iter()
        .filter(|element| element.try_focused().ok().flatten() == Some(true))
        .map(|element| element.path().to_vec())
        .collect();
    holding.iter().find_map(|path| {
        let row = row_message(path.last()?)?;
        let inner = holding
            .iter()
            .any(|other| other.len() > path.len() && other.starts_with(path));
        (!inner).then_some(row)
    })
}

/// The message row focus is in, with the label of what holds it inside the row (`None` for the
/// row itself).
fn focused_in_row(window: &Window) -> Option<(MessageId, Option<String>)> {
    let holding: Vec<ElementSnapshot> = window
        .elements()
        .into_iter()
        .filter(|element| element.try_focused().ok().flatten() == Some(true))
        .collect();
    let deepest = holding.iter().max_by_key(|element| element.path().len())?;
    let row = deepest.path().iter().rev().find_map(row_message)?;
    let inner = row_message(deepest.path().last()?).is_none();
    Some((
        row,
        inner.then(|| deepest.label().map(str::to_owned)).flatten(),
    ))
}

/// Whether `message`'s row shows its actions.
fn actions_of(window: &Window, message: MessageId) -> bool {
    window
        .find_all_by_label(&tr::message_actions_label())
        .iter()
        .any(|bar| bar.path().contains(&row_id(message)))
}

/// What `seed_history` posted that the drive looks for.
struct History {
    first: MessageId,
    newest: MessageId,
    /// A reply far below what it answers, which is `replied`.
    reply: MessageId,
    replied: MessageId,
}

/// Posts `MESSAGES` more messages to `channel` as its owner `name`: short lines, every
/// seventeenth of the oldest `WITH_PICTURES` with a picture of its own (so each loads on its own,
/// after its row is drawn, as the drive reads back past them), and, near the newest, a reply to a
/// message forty before it. The newest have no pictures, whose buttons would be stops of the Tab
/// key in the rows the keyboard's part of the drive passes.
fn seed_history(io: &Io, origin: &str, name: &str, channel: aspen_wire::ChannelId) -> History {
    let owner = support::signed_in(io, origin, name);
    let mut posted: Vec<MessageId> = Vec::new();
    let mut reply = None;
    for n in 0..MESSAGES {
        let mut request = if n % 17 == 3 && n < WITH_PICTURES {
            let shade = u8::try_from(n % 256).unwrap();
            let picture = support::upload(
                &owner,
                io,
                support::picture(480, 320, ImageFormat::Png, [shade, 120, 255 - shade]),
                &format!("picture-{n}.png"),
                "image/png",
                json!({}),
            );
            json!({ "content": format!("Picture {n}."), "attachments": [picture] })
        } else {
            json!({ "content": format!("Message {n} of the history.") })
        };
        if n == MESSAGES - 3 {
            request["replyTo"] = json!(posted[n - 40]);
            request["content"] = json!(format!("Message {n}, a reply to message {}.", n - 40));
        }
        let answer = block_on(owner.call(operations::create_message(
            &channel,
            &serde_json::from_value(request).unwrap(),
        )))
        .expect("posting");
        let id = match answer {
            CreateMessageAnswer::Status201(message) => message.id,
            CreateMessageAnswer::Status202(_) => panic!("message {n} was held"),
        };
        if n == MESSAGES - 3 {
            reply = Some(id);
        }
        posted.push(id);
        // Within the deployment's ten a second for one person in one channel.
        std::thread::sleep(Duration::from_millis(110));
    }
    let first = support::newest_messages(&owner, channel, 1);
    assert_eq!(first[0].id, posted[MESSAGES - 1]);
    // The channel's very first message is `seed_community`'s; read it as the oldest.
    let oldest = block_on(owner.call(operations::list_channel_messages(
        &channel,
        &operations::ListChannelMessagesQuery {
            after: Some(MessageId(uuid::Uuid::nil())),
            limit: Some(1),
            ..Default::default()
        },
    )))
    .expect("reading the first message")
    .data[0]
        .id;
    History {
        first: oldest,
        newest: posted[MESSAGES - 1],
        reply: reply.expect("the reply was posted"),
        replied: posted[MESSAGES - 43],
    }
}

/// Waits as `settle` does for `done`, saving a screen of where the wait stuck before failing.
fn awaited(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
    what: &str,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = std::time::Instant::now();
    settle(cx, window, |window| {
        done(window) || started.elapsed() > Duration::from_secs(45)
    });
    let ready = cx
        .update_window(window, |_, window, _| done(window))
        .unwrap();
    if !ready {
        shot(cx, window, directory, "stuck");
        panic!("{what} never came");
    }
}

fn shot(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path, name: &str) {
    save(cx, window, directory, name);
}

/// Turns the wheel over the message list by `pixels`, up when positive.
fn wheel(cx: &mut HeadlessAppContext, window: AnyWindowHandle, pixels: f32) {
    if pixels != 0. {
        cx.update_window(window, |_, window, cx| {
            window.scroll(
                SharedString::from("messages"),
                ScrollDelta::Pixels(point(px(0.), px(pixels))),
                cx,
            )
        })
        .unwrap();
    }
    settle(cx, window, |_| true);
}

fn row_id(message: MessageId) -> ElementId {
    ElementId::Name(format!("message-{message}").into())
}

/// The message whose row has the id `id` (`row_id`).
fn row_message(id: &ElementId) -> Option<MessageId> {
    let ElementId::Name(name) = id else {
        return None;
    };
    let uuid = name.strip_prefix("message-")?.strip_prefix("message-id-")?;
    let message = MessageId(uuid.parse().ok()?);
    (row_id(message) == *id).then_some(message)
}

fn list_bounds(window: &Window) -> Bounds<Pixels> {
    window.find(SharedString::from("messages")).bounds()
}

/// Every message row drawn, with its bounds.
fn message_rows(window: &Window) -> Vec<(MessageId, Bounds<Pixels>)> {
    window
        .elements()
        .into_iter()
        .filter_map(|element| Some((row_message(element.path().last()?)?, element.bounds())))
        .collect()
}

fn row_bounds(window: &Window, message: MessageId) -> Option<Bounds<Pixels>> {
    message_rows(window)
        .into_iter()
        .find(|(id, _)| *id == message)
        .map(|(_, bounds)| bounds)
}

fn row_bounds_in_view(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    message: MessageId,
) -> Option<Bounds<Pixels>> {
    cx.update_window(window, |_, window, _| {
        let view = list_bounds(window);
        row_bounds(window, message)
            .filter(|row| row.bottom() > view.top() && row.top() < view.bottom())
    })
    .unwrap()
}

fn row_top(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    message: MessageId,
) -> Option<Pixels> {
    settle(cx, window, |_| true);
    cx.update_window(window, |_, window, _| {
        row_bounds(window, message).map(|row| row.top())
    })
    .unwrap()
}

/// The topmost message wholly in view, and where its top is.
fn topmost_in_view(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
) -> Option<(MessageId, Pixels)> {
    cx.update_window(window, |_, window, _| {
        let view = list_bounds(window);
        message_rows(window)
            .into_iter()
            .filter(|(_, row)| row.top() >= view.top() && row.bottom() <= view.bottom())
            .min_by(|a, b| a.1.top().partial_cmp(&b.1.top()).unwrap())
            .map(|(id, row)| (id, row.top()))
    })
    .unwrap()
}
