//! Drives the message list headlessly against a running deployment: reading a long channel back
//! a page at a time, what is in view holding still as pages and pictures arrive above it, newer
//! pages read on scrolling down again, a reply's line jumping to what it answers, the view
//! keeping its bottom edge as the message box grows, moving through the rows by keyboard, a
//! message being edited offering no menu, the rows following the reader's message text size
//! and spacing, reading back through short lines a little longer than the store's window, a
//! text file's card growing as its lines arrive, and the rows mirrored right to left. In a debug
//! build the scroll diagnostics are kept, and must count no jump through reading back and down,
//! the jump to an original, and the message box growing. Saves a screen of each state:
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
use aspen_wire::{AttachmentId, ChannelId, CommunityId, MessageId};
use futures::channel::oneshot;
use futures::executor::block_on;
use gpui_kit::base::LayoutDirection;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use image::ImageFormat;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use support::drive::{
    clear_box, click, click_box, click_label, in_scope, linger, press, save, settle, shows_box,
    sign_in, sign_in_at,
};
use url::Url;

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
    // The app reads files from storage through the `Io` its first window was opened with, for
    // every window after it too, so the card scenario holds its reads back here.
    let reads = HeldReads::default();
    let io = Io::new().unwrap().holding_media(reads.gate());
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &name, &other);
    let history = seed_history(&io, &origin, &name, seeded.channel);

    let mut cx = support::drive::app();
    cx.update(aspen_gpui::scroll_diagnostics::enable);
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
    no_jumps_recorded(&mut cx, window);

    // Shift+Tab back from the message box, past its own controls, reaches the newest row drawn, the
    // list's one stop of the Tab key: the controls in the rows are passed over.
    let newest_drawn = cx
        .update_window(window, |_, window, _| {
            message_rows(window)
                .into_iter()
                .max_by(|a, b| a.1.top().partial_cmp(&b.1.top()).unwrap())
                .map(|(id, _)| id)
        })
        .unwrap()
        .expect("a row is drawn");
    let mut passed = Vec::new();
    let reached = loop {
        press(&mut cx, window, "shift-tab");
        settle(&mut cx, window, |_| true);
        let (reached, on) = cx
            .update_window(window, |_, window, _| {
                let on = window
                    .elements()
                    .into_iter()
                    .filter(|element| element.focused_itself() == Some(true))
                    .find_map(|element| element.label().map(str::to_owned));
                (focused_in_row(window), on)
            })
            .unwrap();
        if let Some(reached) = reached {
            break reached;
        }
        passed.push(on);
        assert!(
            passed.len() < 20,
            "Shift+Tab never reached a row: {passed:?}"
        );
    };
    assert_eq!(
        reached,
        (newest_drawn, None),
        "Shift+Tab from the message box reached the newest row itself"
    );
    println!("Shift+Tab from the message box passed {passed:?} before the newest message");
    let stop = newest_drawn;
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
    // Tab from the row goes through what is in it, its actions last, and past the last of them out
    // of the list; Shift+Tab from the first of them goes back to the row itself.
    press(&mut cx, window, "tab");
    settle(&mut cx, window, |_| true);
    let first = cx
        .update_window(window, |_, window, _| focused_in_row(window))
        .unwrap();
    assert!(
        matches!(first, Some((row, Some(_))) if row == stop),
        "Tab from the row went into it: {first:?}"
    );
    press(&mut cx, window, "shift-tab");
    awaited(
        &mut cx,
        window,
        &directory,
        "the row itself focused from the first control in it",
        |window| focused_row_itself(window) == Some(stop),
    );
    let mut passed = Vec::new();
    loop {
        press(&mut cx, window, "tab");
        settle(&mut cx, window, |_| true);
        match cx
            .update_window(window, |_, window, _| focused_in_row(window))
            .unwrap()
        {
            Some((row, control)) => {
                assert_eq!(row, stop, "Tab went from the row into another");
                passed.extend(control);
            }
            None => break,
        }
        if passed.last() == Some(&tr::add_reaction()) {
            shot(&mut cx, window, &directory, "tab-first-action");
        }
        assert!(passed.len() < 20, "Tab never left the row: {passed:?}");
    }
    assert!(
        passed.contains(&tr::add_reaction()),
        "Tab went through the row's actions: {passed:?}"
    );
    assert_eq!(
        passed.last(),
        Some(&tr::more_message_actions()),
        "Tab left the list from the last of the row's actions"
    );

    // Back in the list, focus is where it was, though the reader scrolled the row out of view
    // meanwhile; and from a control in a row, Up goes to the row above as from the row itself.
    let back = |cx: &mut HeadlessAppContext| {
        let mut presses = 0;
        loop {
            press(cx, window, "shift-tab");
            settle(cx, window, |_| true);
            if let Some(row) = cx
                .update_window(window, |_, window, _| focused_row_itself(window))
                .unwrap()
            {
                break row;
            }
            presses += 1;
            assert!(presses < 20, "Shift+Tab never went back to a row");
        }
    };
    // Only just out of view: scrolled far, the store's window would read an older page and let
    // the row go, and focus would come back to a row in view instead.
    for _ in 0..20 {
        if row_bounds_in_view(&mut cx, window, stop).is_none() {
            break;
        }
        wheel(&mut cx, window, 200.);
    }
    linger(&mut cx, window, Duration::from_millis(300));
    assert_eq!(
        row_bounds_in_view(&mut cx, window, stop),
        None,
        "the row was scrolled out of view"
    );
    assert_eq!(
        back(&mut cx),
        stop,
        "focus came back to the row it was last in"
    );
    awaited(
        &mut cx,
        window,
        &directory,
        "the row focus came back to in view",
        |window| {
            row_bounds(window, stop).is_some_and(|row| {
                let view = list_bounds(window);
                row.top() >= view.top() - px(1.) && row.bottom() <= view.bottom() + px(1.)
            })
        },
    );
    press(&mut cx, window, "tab");
    settle(&mut cx, window, |_| true);
    press(&mut cx, window, "tab");
    settle(&mut cx, window, |_| true);
    assert!(
        cx.update_window(window, |_, window, _| focused_row_itself(window))
            .unwrap()
            .is_none(),
        "focus is on a control in the row"
    );
    press(&mut cx, window, "up");
    awaited(
        &mut cx,
        window,
        &directory,
        "the row above focused from a control",
        |window| focused_row_itself(window) == Some(order[at - 1]),
    );
    press(&mut cx, window, "down");
    awaited(
        &mut cx,
        window,
        &directory,
        "the stop focused again",
        |window| focused_row_itself(window) == Some(stop),
    );
    // Scrolled so far that the store's window lets the row go, focus comes back to a row in view.
    let mut presses = 0;
    while cx
        .update_window(window, |_, window, _| focused_in_row(window))
        .unwrap()
        .is_some()
    {
        press(&mut cx, window, "tab");
        settle(&mut cx, window, |_| true);
        presses += 1;
        assert!(presses < 20, "Tab never left the row");
    }
    let mut wheels = 0;
    while cx
        .update_window(window, |_, window, _| row_bounds(window, stop))
        .unwrap()
        .is_some()
    {
        wheel(&mut cx, window, 3000.);
        linger(&mut cx, window, Duration::from_millis(500));
        wheels += 1;
        assert!(wheels < 40, "the store's window never let the row go");
    }
    let came_back = back(&mut cx);
    assert_ne!(came_back, stop, "the row let go is no longer held");
    assert!(
        row_bounds_in_view(&mut cx, window, came_back).is_some(),
        "focus came back to a row in view"
    );
    shot(&mut cx, window, &directory, "back-after-the-row-went");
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
    // The picker is modal: the pointer over another row meanwhile engages nothing.
    cx.update_window(window, |_, window, cx| {
        let row = row_bounds(window, history.newest).expect("the newest row is drawn");
        let above = point(row.center().x, row.top() - px(24.));
        assert!(
            list_bounds(window).contains(&above),
            "the point above the newest row is in the list: {above:?}"
        );
        window.pointer_move(above, None, cx);
    })
    .unwrap();
    linger(&mut cx, window, Duration::from_millis(300));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .find_all_by_label(&tr::message_actions_label())
                .is_empty(),
            "no row's actions show while the picker is open"
        );
        let away = list_bounds(window).origin - point(px(40.), px(0.));
        window.pointer_move(away, None, cx);
    })
    .unwrap();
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

    focus_outlasts_what_had_it(
        &mut cx,
        window,
        &directory,
        &io,
        &origin,
        &name,
        seeded.channel,
    );

    // A message being edited offers no menu of its own: its field opens a text field's.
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
        editing(window)
    });
    press(&mut cx, window, "shift-f10");
    awaited(&mut cx, window, &directory, "the field's menu", |window| {
        !window.find_all_by_role(Role::Menu).is_empty()
    });
    cx.update_window(window, |_, window, _| {
        let offered: Vec<_> = window
            .find_all_by_role(Role::MenuItem)
            .iter()
            .filter_map(|item| item.label().map(|label| label.to_string()))
            .collect();
        assert!(
            offered.contains(&tr::menu_bar::select_all()),
            "the menu over the field is a text field's: {offered:?}"
        );
        assert!(
            !offered.contains(&tr::copy_message_text()) && !offered.contains(&tr::delete_message()),
            "a message being edited opened its menu: {offered:?}"
        );
    })
    .unwrap();
    shot(&mut cx, window, &directory, "editing-field-menu");
    press(&mut cx, window, "escape");
    awaited(
        &mut cx,
        window,
        &directory,
        "the field's menu closed",
        |window| window.find_all_by_role(Role::Menu).is_empty(),
    );
    cx.update_window(window, |_, window, _| {
        assert!(editing(window), "Escape closed the field's menu alone");
    })
    .unwrap();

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
    awaited(
        &mut cx,
        window,
        &directory,
        "the editor a click opened closed, and the message box focused",
        |window| {
            let message_box = support::drive::message_box(window, "general");
            !editing(window) && message_box.is_some_and(|held| held.try_focused() == Ok(Some(true)))
        },
    );
    // A box of one line grows with the spacing by less than a row, so the row at the top of the
    // view is still in it once it has.
    clear_box(&mut cx, window, "general");
    wheel(&mut cx, window, 1200.);
    linger(&mut cx, window, Duration::from_millis(400));
    let (held, row) = row_at_top(&mut cx, window).expect("a row at the top of the view");
    let (view, gap) = cx
        .update_window(window, |_, window, _| {
            (list_bounds(window), gap_below(window, row))
        })
        .unwrap();
    // The list keeps the share of the item above the view, and the item is the row with the gap
    // above it.
    let into_item = (view.top() - (row.top() - gap)) / (row.size.height + gap);
    write(AccountValue::new(&MESSAGE_SPACING, &1.4));
    awaited(
        &mut cx,
        window,
        &directory,
        "the row at the top spaced wider",
        |window| row_bounds(window, held).is_some_and(|wider| wider.size.height > row.size.height),
    );
    linger(&mut cx, window, Duration::from_millis(300));
    // The row's item keeps the share of it above the view, and the view then keeps its bottom
    // edge as the message box below it grows with the spacing.
    cx.update_window(window, |_, window, _| {
        let wider = row_bounds(window, held).expect("the row at the top is drawn");
        let now = list_bounds(window);
        let expected =
            into_item * (wider.size.height + gap) - gap + (view.size.height - now.size.height);
        let above = now.top() - wider.top();
        assert!(
            (above - expected).abs() <= px(1.),
            "the row at the top kept its place as the spacing changed: {above:?} of it above \
             the view, {expected:?} expected ({row:?} in {view:?}, then {wider:?} in {now:?})"
        );
    })
    .unwrap();
    shot(&mut cx, window, &directory, "spacing-wider");

    reading_back_short_lines(
        &mut cx,
        &origin,
        &name,
        &other,
        seeded.community,
        &directory,
    );
    text_card_growing(
        &mut cx,
        &reads,
        &origin,
        &name,
        &other,
        seeded.community,
        &directory,
    );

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

/// How many short lines `reading_back_short_lines` reads back through: a little more than the
/// store's window of 300, so reading back to the first drops the newest.
const SHORT_LINES: usize = 320;

/// Focus goes on to what is nearest where what had it goes from the list: from a spoiler, once
/// revealed, and an editor, once closed, to its message, and from a message deleted, by another
/// device or from its own menu, to the one that takes its place, or the one before the last. Ends
/// on the message that was newest.
fn focus_outlasts_what_had_it(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
    io: &Io,
    origin: &str,
    name: &str,
    channel: ChannelId,
) {
    let me = support::signed_in(io, origin, name);
    let before = cx
        .update_window(window, |_, window, _| focused_in_row(window))
        .unwrap()
        .expect("focus is in a row")
        .0;
    let spoiled = post_line(&me, channel, "The ending: ||they all lived||");
    let last = post_line(&me, channel, "Said after it");
    let on = |cx: &mut HeadlessAppContext, what: &str, row: MessageId| {
        awaited(cx, window, directory, what, |window| {
            focused_row_itself(window) == Some(row)
        });
    };
    awaited(cx, window, directory, "the messages posted", |window| {
        row_bounds(window, last).is_some()
    });
    press(cx, window, "down");
    on(cx, "the message with a spoiler", spoiled);
    let tab_until = |cx: &mut HeadlessAppContext, label: &str| {
        for _ in 0..20 {
            press(cx, window, "tab");
            settle(cx, window, |_| true);
            let reached = cx
                .update_window(window, |_, window, _| {
                    let deepest = window
                        .elements()
                        .into_iter()
                        .filter(|element| element.try_focused().ok().flatten() == Some(true))
                        .max_by_key(|element| element.path().len());
                    deepest.and_then(|element| element.label().map(str::to_owned))
                })
                .unwrap();
            if reached.as_deref() == Some(label) {
                return;
            }
        }
        shot(cx, window, directory, "stuck");
        panic!("Tab never reached {label:?}");
    };
    let tap = |cx: &mut HeadlessAppContext, key: &str| {
        cx.update_window(window, |_, window, cx| {
            window.key_down(key, false, cx);
            window.key_up(key, cx);
        })
        .unwrap();
    };
    tab_until(cx, &tr::reveal_spoiler());
    press(cx, window, "enter");
    on(cx, "the message once its spoiler was revealed", spoiled);

    block_on(me.call(operations::delete_message(&spoiled))).expect("deleting");
    on(cx, "the message after the one deleted", last);

    tab_until(cx, &tr::edit_message());
    tap(cx, "enter");
    awaited(cx, window, directory, "the editor", |window| {
        editing(window)
    });
    press(cx, window, "escape");
    on(cx, "the message once its editor was closed", last);

    tab_until(cx, &tr::more_message_actions());
    press(cx, window, "enter");
    awaited(cx, window, directory, "the message's menu", |window| {
        !window.find_all_by_role(Role::Menu).is_empty()
    });
    press(cx, window, "up");
    press(cx, window, "enter");
    awaited(cx, window, directory, "the question", |window| {
        !window.find_all_by_role(Role::AlertDialog).is_empty()
            || !window.find_all_by_role(Role::Dialog).is_empty()
    });
    linger(cx, window, Duration::from_millis(300));
    shot(cx, window, directory, "deleting");
    tab_until(cx, &tr::delete());
    tap(cx, "space");
    on(cx, "the message before the last, deleted", before);
}

/// Reads back by gentle strokes of the wheel through a channel of short lines a little longer
/// than the window the store keeps, in a window tall enough that all of what the store holds is
/// within reading ahead, as the TypeScript client's `historyScroll.spec.ts` reads back on a tall
/// phone: no message in view leaves the list at any step, nothing in view moves while the
/// reader rests, and nothing newer is read meanwhile, which would drop what was read back.
fn reading_back_short_lines(
    cx: &mut HeadlessAppContext,
    origin: &str,
    owner: &str,
    reader: &str,
    community: CommunityId,
    directory: &Path,
) {
    // Every read of the messages at this path, from when the reader begins and it is set: those
    // before one the reader holds, which show the watch sees their reads, and those after one.
    let watched = Arc::new(OnceLock::<String>::new());
    let (older_reads, newer_reads) = (Arc::new(Mutex::new(0)), Arc::new(Mutex::new(Vec::new())));
    let io = Io::new().unwrap().watched({
        let (watched, older_reads, newer_reads) =
            (watched.clone(), older_reads.clone(), newer_reads.clone());
        move |request| {
            let url = Url::parse(&request.url).expect("a request's URL");
            if watched.get().is_none_or(|messages| url.path() != messages) {
                return;
            }
            if url.query_pairs().any(|(name, _)| name == "after") {
                newer_reads.lock().unwrap().push(request.url.clone());
            }
            if url.query_pairs().any(|(name, _)| name == "before") {
                *older_reads.lock().unwrap() += 1;
            }
        }
    });
    let window = sign_in_at(cx, &io, origin, reader, size(px(1100.), px(1400.)));
    settle(cx, window, |window| shows_box(window, "general"));
    // Made once the reader is in, so only the event stream can show it to them, and its row says
    // that their stream is connected. A channel opened before then is given its lines of the last
    // minute by the stream's replay, and so reads fewer older pages, at a time of the replay's.
    let poster = support::signed_in(&Io::new().unwrap(), origin, owner);
    let channel = block_on(
        poster.call(operations::create_channel(&support::request(json!({
            "community": community, "name": "short-lines", "sortIndex": 2, "ty": "text",
        })))),
    )
    .expect("making the channel of short lines")
    .id;
    settle(cx, window, |window| {
        !window
            .find_all(SharedString::from(format!("channel-{}", channel.0)))
            .is_empty()
    });
    let mut lines = Vec::with_capacity(SHORT_LINES);
    for n in 1..=SHORT_LINES {
        lines.push(post_line(&poster, channel, &format!("Line {n}")));
    }
    let (first, newest) = (lines[0], lines[SHORT_LINES - 1]);
    open_channel(cx, window, channel);
    awaited(cx, window, directory, "the newest short line", |window| {
        row_bounds(window, newest).is_some()
    });
    // History pages in ahead of a reader who has not yet moved, and what they read stays.
    linger(cx, window, Duration::from_secs(3));
    assert!(
        row_bounds_in_view(cx, window, newest).is_some(),
        "the newest line is still in view once history has paged in"
    );
    watched
        .set(format!("/api/v1/channels/{}/messages", channel.0))
        .unwrap();

    let in_view = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| {
            let view = list_bounds(window);
            message_rows(window)
                .into_iter()
                .filter(|(_, row)| row.bottom() > view.top() && row.top() < view.bottom())
                .collect::<Vec<_>>()
        })
        .unwrap()
    };
    let mut strokes = 0;
    while row_bounds_in_view(cx, window, first).is_none() {
        // A gentle stroke back through history, and a pause to read, in which nothing may move.
        for _ in 0..10 {
            let before = in_view(cx);
            wheel(cx, window, 15.);
            // The list draws only the rows in view, so a row is missed only where the step
            // leaves it in view: one gone from there has left the window the store keeps.
            let gone: Vec<MessageId> = cx
                .update_window(window, |_, window, _| {
                    let view = list_bounds(window);
                    before
                        .iter()
                        .filter(|(_, row)| {
                            row.bottom() + px(15.) > view.top()
                                && row.top() + px(15.) < view.bottom()
                        })
                        .map(|(message, _)| *message)
                        .filter(|message| row_bounds(window, *message).is_none())
                        .collect()
                })
                .unwrap();
            if !gone.is_empty() {
                shot(cx, window, directory, "stuck");
                panic!("messages in view left the list on stroke {strokes}: {gone:?}");
            }
        }
        let resting = in_view(cx);
        linger(cx, window, Duration::from_millis(800));
        let rested = in_view(cx);
        for (message, row) in &resting {
            let now = rested.iter().find(|(held, _)| held == message);
            if now.is_none_or(|(_, now)| (now.top() - row.top()).abs() > px(1.)) {
                shot(cx, window, directory, "stuck");
                panic!(
                    "the view changed while the reader rested after stroke {strokes}: \
                     {message:?} was at {:?}, now {now:?}",
                    row.top()
                );
            }
        }
        strokes += 1;
        if strokes == 200 {
            shot(cx, window, directory, "stuck");
            panic!("the first line never came into view");
        }
    }
    shot(cx, window, directory, "short-lines-first");
    assert!(
        *older_reads.lock().unwrap() > 0,
        "the reader's reads of older pages were watched"
    );
    let newer_reads = newer_reads.lock().unwrap().clone();
    assert!(
        newer_reads.is_empty(),
        "reading back read newer messages: {newer_reads:?}"
    );
    // Reading back to the first of more than the store keeps let go of the newest.
    settle(cx, window, |window| {
        window.try_find_by_label(&tr::jump_to_latest()).is_some()
    });
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
}

/// A text file's card stands in skeleton until its first lines arrive, and then grows, keeping
/// the reader's place as `message-rendering/attachments.md` holds: at the latest, a card
/// arriving keeps the list at its end; scrolled back with the card above the view, the row at the
/// top of the view stays where it is. Each card's lines are held back (`HeldReads`) until its
/// skeleton has been seen and the reader is in place.
fn text_card_growing(
    cx: &mut HeadlessAppContext,
    held: &HeldReads,
    origin: &str,
    owner: &str,
    reader: &str,
    community: CommunityId,
    directory: &Path,
) {
    let io = &Io::new().unwrap();
    let poster = support::signed_in(io, origin, owner);
    let channel = block_on(
        poster.call(operations::create_channel(&support::request(json!({
            "community": community, "name": "cards", "sortIndex": 3, "ty": "text",
        })))),
    )
    .expect("making the channel of cards")
    .id;
    let upload_card = |name: &str| {
        let log: String = (1..=40).map(|n| format!("line {n} of {name}\n")).collect();
        let file = support::upload(&poster, io, log.into_bytes(), name, "text/plain", json!({}));
        (file, name.to_owned())
    };
    let post_card = |(file, name): (AttachmentId, String)| {
        let message = match block_on(
            poster.call(operations::create_message(
                &channel,
                &serde_json::from_value(json!({ "content": "The notes.", "attachments": [file] }))
                    .unwrap(),
            )),
        )
        .expect("posting a card")
        {
            CreateMessageAnswer::Status201(message) => message.id,
            CreateMessageAnswer::Status202(_) => panic!("the card was held"),
        };
        std::thread::sleep(Duration::from_millis(110));
        (message, (message, name))
    };
    let earlier_file = upload_card("earlier.txt");
    let (earlier, earlier_card) = post_card(earlier_file.clone());
    let mut newest = earlier;
    for n in 1..=40 {
        newest = post_line(&poster, channel, &format!("After the notes, line {n}."));
    }

    // Scrolled back: the reader reads back to the earlier card and then on past it, so it lies
    // above the view as its lines arrive. Its lines are held back from the start, in case the
    // channel opens with the card near enough to be read.
    held.hold(earlier_file.0);
    let window = sign_in(cx, io, origin, reader);
    settle(cx, window, |window| shows_box(window, "general"));
    open_channel(cx, window, channel);
    awaited(cx, window, directory, "the cards' channel", |window| {
        shows_box(window, "cards") && row_bounds(window, newest).is_some()
    });
    linger(cx, window, Duration::from_secs(1));
    let mut strokes = 0;
    let skeleton = loop {
        match cx
            .update_window(window, |_, window, _| card_state(window, &earlier_card))
            .unwrap()
        {
            Card::Unseen => {}
            Card::Waiting(skeleton) => break skeleton,
            Card::Read(_) => panic!("earlier.txt was drawn with its lines while they were held"),
        }
        wheel(cx, window, 60.);
        strokes += 1;
        assert!(strokes < 200, "reading back never reached earlier.txt");
    };
    let below = cx
        .update_window(window, |_, window, _| {
            row_bounds(window, earlier)
                .expect("the card's row is drawn")
                .bottom()
                - list_bounds(window).top()
        })
        .unwrap();
    wheel(cx, window, -f32::from(below + px(60.)));
    let card_above = cx
        .update_window(window, |_, window, _| {
            row_bounds(window, earlier)
                .is_none_or(|card| card.bottom() <= list_bounds(window).top())
        })
        .unwrap();
    assert!(card_above, "earlier.txt lies above the view");
    let (top_row, top) = topmost_in_view(cx, window).expect("a message in view");
    held.let_go(cx);
    linger(cx, window, Duration::from_secs(1));
    let now = row_top(cx, window, top_row);
    if now != Some(top) {
        shot(cx, window, directory, "stuck");
        panic!("the row at the top of the view moved from {top:?} to {now:?} as a card above grew");
    }
    // Back at the card, it shows its lines, grown from its skeleton.
    let mut strokes = 0;
    while !cx
        .update_window(window, |_, window, _| {
            row_bounds(window, earlier).is_some_and(|card| card.top() >= list_bounds(window).top())
        })
        .unwrap()
    {
        wheel(cx, window, 60.);
        strokes += 1;
        assert!(
            strokes < 100,
            "reading back never reached earlier.txt again"
        );
    }
    lines_came(cx, window, &earlier_card, skeleton);
    shot(cx, window, directory, "card-grown-above");

    // At the latest, a card arrives: the list stays at its end as it grows.
    let mut strokes = 0;
    while row_bounds_in_view(cx, window, newest).is_none() {
        wheel(cx, window, -500.);
        strokes += 1;
        assert!(strokes < 50, "reading down never reached the newest");
    }
    wheel(cx, window, -500.);
    linger(cx, window, Duration::from_millis(500));
    let live_file = upload_card("live.txt");
    held.hold(live_file.0);
    let (live, live_card) = post_card(live_file);
    let (skeleton, gap) = first_drawn(cx, window, &live_card, |window, _| {
        let row = row_bounds(window, live).expect("the card's row is drawn");
        list_bounds(window).bottom() - row.bottom()
    });
    held.let_go(cx);
    let grown = lines_came(cx, window, &live_card, skeleton);
    let now = cx
        .update_window(window, |_, window, _| {
            list_bounds(window).bottom()
                - row_bounds(window, live).expect("the card's row").bottom()
        })
        .unwrap();
    if (now - gap).abs() > px(1.) {
        shot(cx, window, directory, "stuck");
        panic!("the list left its end as the card grew from {skeleton:?} to {grown:?}");
    }
    shot(cx, window, directory, "card-grown-at-the-latest");
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
}

/// Holds back reads of one file from storage, until let go: the list driver's
/// [`Io::holding_media`].
#[derive(Clone, Default)]
struct HeldReads(Arc<Mutex<Holding>>);

#[derive(Default)]
struct Holding {
    /// The file whose reads are held back, named by a whole segment of the read's path.
    file: Option<String>,
    held: Vec<oneshot::Sender<()>>,
    /// Every read asked for while holding, for a failure to name.
    asked: Vec<String>,
}

impl HeldReads {
    fn gate(&self) -> impl Fn(&str) -> Option<oneshot::Receiver<()>> + Send + Sync + 'static {
        let reads = self.0.clone();
        move |url| {
            let mut reads = reads.lock().unwrap();
            let file = reads.file.clone()?;
            reads.asked.push(url.to_owned());
            let url = Url::parse(url).expect("a read of a whole URL");
            if !url.path_segments()?.any(|segment| segment == file) {
                return None;
            }
            let (let_go, wait) = oneshot::channel();
            reads.held.push(let_go);
            Some(wait)
        }
    }

    /// Holds back every read of `file` from now.
    fn hold(&self, file: AttachmentId) {
        self.0.lock().unwrap().file = Some(file.0.to_string());
    }

    /// Waits for a read of the file to be held back (the app asks for it as the card is first
    /// laid out, from a task of its own), then lets it go on and holds back no more.
    fn let_go(&self, cx: &mut HeadlessAppContext) {
        let started = Instant::now();
        loop {
            cx.run_until_parked();
            let mut reads = self.0.lock().unwrap();
            if !reads.held.is_empty() {
                reads.file = None;
                reads.asked.clear();
                for read in std::mem::take(&mut reads.held) {
                    let _ = read.send(());
                }
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "no read of {:?} was asked for; the reads asked for: {:?}",
                reads.file,
                reads.asked
            );
            drop(reads);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Draws frames until one draws `card`, and then, in that frame, before anything else runs,
/// answers its skeleton's height and what `then` finds.
fn first_drawn<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    card: &(MessageId, String),
    mut then: impl FnMut(&mut Window, &mut App) -> T,
) -> (Pixels, T) {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let drawn = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                match card_state(window, card) {
                    Card::Unseen => None,
                    Card::Waiting(skeleton) => Some((skeleton, then(window, cx))),
                    Card::Read(_) => panic!("{} was drawn first with its lines", card.1),
                }
            })
            .unwrap();
        if let Some(drawn) = drawn {
            return drawn;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{} was never drawn",
            card.1
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits for `card`'s lines, and answers how tall its row grew from `skeleton`.
fn lines_came(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    card: &(MessageId, String),
    skeleton: Pixels,
) -> Pixels {
    let started = Instant::now();
    let grown = loop {
        settle(cx, window, |_| true);
        match cx
            .update_window(window, |_, window, _| card_state(window, card))
            .unwrap()
        {
            Card::Read(height) => break height,
            Card::Waiting(skeleton) => assert!(
                started.elapsed() < Duration::from_secs(20),
                "{}'s lines never came; it stands {skeleton:?} tall",
                card.1
            ),
            Card::Unseen => panic!("{} went from the view while the reader rested", card.1),
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(
        grown > skeleton,
        "{} grew from its skeleton's {skeleton:?}, to {grown:?}",
        card.1
    );
    linger(cx, window, Duration::from_millis(300));
    grown
}

/// Where a text file's card stands, by its message's row and the region of its lines, and how
/// tall the row is. A skeleton makes no node to find, so a drawn row without the lines' region is
/// taken for one; the read held back meanwhile (`HeldReads`) and the row growing once it is let go
/// bear that out.
#[derive(Clone, Copy, Debug)]
enum Card {
    /// Not drawn.
    Unseen,
    /// Drawn, without its lines.
    Waiting(Pixels),
    /// Showing its lines.
    Read(Pixels),
}

fn card_state(window: &Window, (message, name): &(MessageId, String)) -> Card {
    let Some(row) = row_bounds(window, *message) else {
        return Card::Unseen;
    };
    if window
        .try_find_by_label(&tr::text_attachment_label(name))
        .is_some()
    {
        Card::Read(row.size.height)
    } else {
        Card::Waiting(row.size.height)
    }
}

/// Opens `channel` from the channel list by its row, whose name says whether it is unread.
fn open_channel(cx: &mut HeadlessAppContext, window: AnyWindowHandle, channel: ChannelId) {
    let row = SharedString::from(format!("channel-{}", channel.0));
    settle(cx, window, |window| {
        !window.find_all(row.clone()).is_empty()
    });
    cx.update_window(window, |_, window, cx| {
        let row = window.find(row);
        click(window, &row, cx);
    })
    .unwrap();
}

/// Posts `content` to `channel` as `poster`, within the deployment's ten a second for one
/// person in one channel.
fn post_line(poster: &Client, channel: ChannelId, content: &str) -> MessageId {
    let answer = block_on(poster.call(operations::create_message(
        &channel,
        &serde_json::from_value(json!({ "content": content })).unwrap(),
    )))
    .expect("posting");
    std::thread::sleep(Duration::from_millis(110));
    match answer {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("{content:?} was held"),
    }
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
            &Default::default(),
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

/// Whether a message is being rewritten: the field of it is drawn.
fn editing(window: &Window) -> bool {
    window
        .find_all_by_label(&tr::edit_message_label())
        .iter()
        .any(|element| element.role() == Some(Role::MultilineTextInput))
}

/// The message row focus is in, itself or a control inside it.
fn focused_row_in(window: &Window) -> Option<MessageId> {
    window
        .elements()
        .into_iter()
        .filter_map(|element| Some((row_message(element.path().last()?)?, element)))
        .find(|(_, row)| row.focused() == Some(true))
        .map(|(message, _)| message)
}

/// The row focus is on itself, rather than on a control inside it.
fn focused_row_itself(window: &Window) -> Option<MessageId> {
    window
        .elements()
        .into_iter()
        .filter(|element| element.focused_itself() == Some(true))
        .find_map(|element| row_message(element.path().last()?))
}

/// The message row focus is in, with the label of the control inside the row that holds it: empty
/// for one whose focus no query sees, as one with a focus of its own making has, and `None` for the
/// row itself.
fn focused_in_row(window: &Window) -> Option<(MessageId, Option<String>)> {
    let row = focused_row_in(window)?;
    if focused_row_itself(window) == Some(row) {
        return Some((row, None));
    }
    let control = window
        .elements()
        .into_iter()
        .filter(|element| element.try_focused().ok().flatten() == Some(true))
        .max_by_key(|element| element.path().len())
        .filter(|element| row_message(element.path().last().unwrap()).is_none())
        .and_then(|element| element.label().map(str::to_owned));
    Some((row, Some(control.unwrap_or_default())))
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

/// The scroll diagnostics, kept in a debug build, saw the list do nothing but what was meant
/// through reading back and down, the pages and pictures arriving, the jump to an original,
/// and the message box growing; and the record they copy tells of the wheel and the pages.
fn no_jumps_recorded(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    if !cfg!(debug_assertions) {
        return;
    }
    cx.update_window(window, |_, window, _| {
        let log = window
            .find_all(SharedString::from("scroll-jump-log"))
            .first()
            .and_then(|log| log.label().map(str::to_string));
        assert!(
            window
                .try_find_by_label("scroll-diagnostics jumps 0")
                .is_some(),
            "the scroll diagnostics count no jump; the first: {log:?}"
        );
    })
    .unwrap();
    click_label(cx, window, "Copy log");
    let record = cx
        .update(|cx| cx.read_from_clipboard())
        .and_then(|copied| copied.text())
        .expect("the record was copied");
    for told in [
        "wheel moved",
        "rows ",
        "holding row",
        "viewport ",
        "bottom edge kept moved",
    ] {
        assert!(
            record.contains(told),
            "the record tells of {told:?}:\n{record}"
        );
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

/// What stands between the row drawn at `row` and the next one down, which the list draws as part
/// of the next row's item, above the row.
fn gap_below(window: &Window, row: Bounds<Pixels>) -> Pixels {
    message_rows(window)
        .into_iter()
        .map(|(_, below)| below.top() - row.bottom())
        .filter(|gap| *gap >= px(0.))
        .reduce(|least, gap| if gap < least { gap } else { least })
        .expect("a row below the row at the top")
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
