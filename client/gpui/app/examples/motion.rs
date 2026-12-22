//! Drives the app's motion headlessly against a running deployment, moving the executor's clock
//! itself so each animation is caught as it starts, halfway, and settled: a message arriving
//! rising into place while history arrives still, the Jump to latest pill rising, the member
//! list sliding in from the inline end, a category's channels dropping in as it unfolds, a
//! channel moved by keyboard gliding to its new place, a channel's menu arriving from above and
//! fading out where it rested once dismissed, the pins popover fading out as it closes, a
//! submenu fading out where it was as the pointer moves to another row of its menu, the
//! member drawer sliding in and out of a medium window, a deleted message's space closing and an
//! arrival held until it has closed, a reaction chip popping in and its count popping as it grows,
//! a mention badge popping as it grows, a file attached growing into the tray, the device's reduced
//! motion keeping the fades and dropping the travel, and the reader's animation speed. A scale is
//! read from the quads the frame painted (`Window::painted_quads`), which the scale stretches about
//! the element's centre while its layout keeps its size, and a count's from how much ink its digits
//! cover. Saves a screen of each state:
//! `cargo run -p aspen_gpui --example motion -- http://127.0.0.1:19500 <directory>`. The
//! deployment must allow registration without an invite.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_api::operations::CreateMessageAnswer;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_core::presence::{DURATIONS, duration_name, status_name};
use aspen_client_io::Io;
use aspen_wire::user::UserOnlineStatus;
use aspen_wire::{ChannelId, MessageId};
use futures::executor::block_on;
use gpui_kit::base::SystemReducedMotion;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::drive::{
    BoxOf, click, find_with_role, listed_channel, message_box, press, save, settle, settle_on,
    shows_box, sign_in, sign_in_at, status_choice,
};

/// How far something travels as it appears (`motion::DISTANCE`), and a panel
/// (`motion::PANEL_DISTANCE`).
const DISTANCE: f32 = 4.;
const PANEL_DISTANCE: f32 = 24.;
/// How far something that pops swells at its height, halfway through (`motion::POP`).
const POP: f32 = 1.18;
/// How long a pop takes (`motion::Token::Slow`), and an appearance (`Token::Base`).
const SLOW: u64 = 270;
const BASE: u64 = 200;
/// How small a file attached grows in from (`motion::ZOOM`).
const ZOOM: f32 = 0.96;

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &name, &other);
    // One session each for every request, within the deployment's limit of sign-ins.
    let owner = support::signed_in(&io, &origin, &name);
    let guest = support::signed_in(&io, &origin, &other);
    seed_projects(&owner, seeded.channel);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &name);
    settle(&mut cx, window, |window| shows_box(window, "general"));
    settle_on(&mut cx, window, "the newest message", |window| {
        row_bounds(window, seeded.newest).is_some()
    });
    // From here motion is drawn, its clock moving only as the drive moves it.
    cx.update(|cx| aspen_gpui::motion::hold_still(false, cx));
    settled(&mut cx, window);

    history_arrives_still(&mut cx, window, seeded.newest);
    arriving_rises(&mut cx, window, &guest, seeded.channel, &directory);
    the_pill_rises(&mut cx, window, &directory);
    the_member_list_slides_in(&mut cx, window, &directory);
    a_category_unfolding_drops_its_channels_in(&mut cx, window, &directory);
    a_channel_moved_glides(&mut cx, window, &directory);
    a_menu_arrives_from_its_side(&mut cx, window, &directory);
    a_popover_leaves_before_it_goes(&mut cx, window, &directory);
    a_closed_submenu_fades_out(&mut cx, window, &directory);
    the_member_drawer_slides_in_and_out(&mut cx, &io, &origin, &name, &directory);
    a_thread_is_the_page_on_one_pane(
        &mut cx,
        &io,
        &origin,
        &name,
        &owner,
        seeded.channel,
        &directory,
    );
    a_deleted_message_leaves_a_closing_space(
        &mut cx,
        window,
        &owner,
        &guest,
        seeded.channel,
        &directory,
    );
    a_reaction_pops_in_and_its_count_pops_as_it_grows(
        &mut cx,
        window,
        &owner,
        &guest,
        seeded.channel,
        &directory,
    );
    a_mention_badge_pops_as_it_grows(&mut cx, window, &owner, &guest, seeded.channel, &directory);
    a_file_attached_grows_in(&mut cx, window, &directory);
    reduced_motion_fades_in_place(&mut cx, window, &guest, seeded.channel, &directory);
    the_speed_scales_the_motion(&mut cx, window, &owner, &guest, seeded.channel);
    println!("motion: every check passed");
}

/// Gives the community a category, Projects, folded, holding two channels.
fn seed_projects(owner: &Client, general: ChannelId) {
    let community = block_on(owner.call(operations::get_channel(&general)))
        .expect("reading general")
        .community
        .expect("general is in a community");
    let projects = block_on(owner.call(operations::create_category(
        &community,
        &request(json!({ "name": "Projects", "sortIndex": 0 })),
    )))
    .expect("making a category")
    .id;
    for (at, name) in ["design", "plans"].into_iter().enumerate() {
        block_on(owner.call(operations::create_channel(&request(json!({
            "community": community, "name": name, "sortIndex": at, "ty": "text",
            "parentCategory": projects,
        })))))
        .expect("making a channel");
    }
    block_on(owner.call(operations::collapse_category(&projects))).expect("folding Projects");
}

/// What is shown once the history read on opening is drawn: no row is moving, the clock never
/// having moved.
fn history_arrives_still(cx: &mut HeadlessAppContext, window: AnyWindowHandle, newest: MessageId) {
    let before = top_of(cx, window, newest);
    advance(cx, window, 300);
    assert_eq!(
        top_of(cx, window, newest),
        before,
        "history read in arrived still"
    );
}

/// A message posted while the channel is shown rises into place: it starts a few pixels below
/// its place, unseen, and settles over `--motion-base`. One whose first frame comes more than a
/// second after it arrived is drawn still, as history is (`ARRIVING_MS`), which a busy machine
/// can do to one message, so another is posted then, a few times at most.
fn arriving_rises(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    guest: &Client,
    channel: ChannelId,
    directory: &Path,
) {
    const TRIES: usize = 4;
    let mut travelled = Vec::new();
    while travelled.len() < TRIES {
        let message = post(guest, channel, "Arriving while shown");
        settle_on(cx, window, "the arrival", |window| {
            row_bounds(window, message).is_some()
        });
        let start = top_of(cx, window, message);
        save(cx, window, directory, "arriving-start");
        advance(cx, window, 20);
        let midway = top_of(cx, window, message);
        save(cx, window, directory, "arriving-midway");
        advance(cx, window, 300);
        let end = top_of(cx, window, message);
        save(cx, window, directory, "arriving-settled");
        travelled.push(start - end);
        if start == end {
            continue;
        }
        assert_eq!(
            start - end,
            px(DISTANCE),
            "the arrival started {DISTANCE} pixels below its place"
        );
        assert!(
            midway < start && midway > end,
            "the arrival was on its way at 20ms: {start:?}, {midway:?}, {end:?}"
        );
        return;
    }
    panic!("no arrival rose into place: {travelled:?}");
}

/// Scrolled back, the pill offering the latest rises into place over the list.
fn the_pill_rises(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    cx.update_window(window, |_, window, cx| {
        window.scroll(
            SharedString::from("messages"),
            ScrollDelta::Pixels(point(px(0.), px(2400.))),
            cx,
        )
    })
    .unwrap();
    settle_on(cx, window, "the pill", |window| {
        window.try_find_by_label(&tr::jump_to_latest()).is_some()
    });
    let pill = |cx: &mut HeadlessAppContext| bounds_of(cx, window, &tr::jump_to_latest());
    let start = pill(cx);
    save(cx, window, directory, "pill-start");
    advance(cx, window, 300);
    let end = pill(cx);
    save(cx, window, directory, "pill-settled");
    assert_eq!(start.top() - end.top(), px(DISTANCE), "the pill rose");
    // Back to the latest, for what follows.
    cx.update_window(window, |_, window, cx| {
        let pill = window.find_by_label(&tr::jump_to_latest());
        click(window, &pill, cx);
    })
    .unwrap();
    settle_on(cx, window, "the pill going", |window| {
        window.try_find_by_label(&tr::jump_to_latest()).is_none()
    });
    settled(cx, window);
}

/// Hidden and shown again, the member list's pane slides in from the inline end.
fn the_member_list_slides_in(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
) {
    // The pane's heading, heard and not seen, stands at its corner.
    let heading = || SharedString::from("member-pane-heading");
    let pane = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| {
            window.try_find(heading()).map(|pane| pane.bounds())
        })
        .unwrap()
    };
    settle_on(cx, window, "the member list", |window| {
        window.try_find(heading()).is_some()
    });
    let resting = pane(cx).unwrap();
    click_label(cx, window, &tr::hide_members());
    settle_on(cx, window, "the member list hidden", |window| {
        window.try_find(heading()).is_none()
    });
    click_label(cx, window, &tr::show_members());
    settle_on(cx, window, "the member list shown", |window| {
        window.try_find(heading()).is_some()
    });
    let start = pane(cx).unwrap();
    save(cx, window, directory, "members-start");
    advance(cx, window, 400);
    let end = pane(cx).unwrap();
    assert_eq!(end, resting, "the pane came to rest where it was");
    assert_eq!(
        start.left() - end.left(),
        px(PANEL_DISTANCE),
        "the pane slid in from the end"
    );
}

/// A message deleted while shown leaves a space of its height that closes, so the message below
/// it moves up into its place rather than jumping.
fn a_deleted_message_leaves_a_closing_space(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    guest: &Client,
    general: ChannelId,
    directory: &Path,
) {
    click_option(cx, window, "general");
    settle(cx, window, |window| shows_box(window, "general"));
    let above = post(owner, general, "Above the one deleted");
    let gone = post(guest, general, "To be deleted");
    let below = post(guest, general, "Below the one deleted");
    settle_on(cx, window, "the three messages", |window| {
        [above, gone, below]
            .iter()
            .all(|message| row_bounds(window, *message).is_some())
    });
    settled(cx, window);
    // The message's height, and what stands between two messages.
    let (height, apart) = cx
        .update_window(window, |_, window, _| {
            let gone = row_bounds(window, gone).unwrap();
            (
                gone.size.height,
                gone.top() - row_bounds(window, above).unwrap().bottom(),
            )
        })
        .unwrap();
    let gap = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| {
            row_bounds(window, below)
                .expect("the message below is drawn")
                .top()
                - row_bounds(window, above)
                    .expect("the message above is drawn")
                    .bottom()
        })
        .unwrap()
    };
    let whole = gap(cx);

    block_on(guest.call(operations::delete_message(&gone))).expect("deleting a message");
    settle_on(cx, window, "the deletion", |window| {
        row_bounds(window, gone).is_none()
    });
    advance(cx, window, 0);
    let start = gap(cx);
    advance(cx, window, 100);
    let midway = gap(cx);
    save(cx, window, directory, "departing-midway");
    advance(cx, window, 400);
    let end = gap(cx);
    assert!(
        (start - whole).abs() < px(1.),
        "the space started smaller than the message's room: {start:?} of {whole:?}, for {height:?}"
    );
    assert!(
        end < midway && midway < start,
        "the space was not closing halfway: {midway:?} between {start:?} and {end:?}"
    );
    assert_eq!(end, apart, "the space did not close entirely");
    a_window_change_waits_for_a_closing_space(cx, window, owner, guest, general, directory);
}

/// A change to the window while a deleted message's space closes (here a message arriving) is
/// held until the space has closed, then taken in (`useShownWindow`): the arrival is not drawn
/// while the clock stands midway through the closing, however long the drive waits for it, and
/// is drawn in the frame the closing ends.
fn a_window_change_waits_for_a_closing_space(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    guest: &Client,
    general: ChannelId,
    directory: &Path,
) {
    let above = post(owner, general, "Above the second one deleted");
    let gone = post(guest, general, "The second to be deleted");
    settle_on(cx, window, "the two messages", |window| {
        [above, gone]
            .iter()
            .all(|message| row_bounds(window, *message).is_some())
    });
    settled(cx, window);
    block_on(guest.call(operations::delete_message(&gone))).expect("deleting a message");
    settle_on(cx, window, "the deletion", |window| {
        row_bounds(window, gone).is_none()
    });
    advance(cx, window, 0);
    advance(cx, window, 100);
    let arrival = post(owner, general, "Arriving while the space closes");
    // Real time passes, the deployment's event with it, while the clock stays midway.
    let waited = std::time::Instant::now();
    while waited.elapsed() < Duration::from_millis(1500) {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        let drawn = cx
            .update_window(window, |_, window, _| row_bounds(window, arrival).is_some())
            .unwrap();
        if drawn {
            save(cx, window, directory, "departing-not-held");
        }
        assert!(
            !drawn,
            "the arrival was taken in while the deleted message's space was still closing"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    save(cx, window, directory, "departing-held");
    advance(cx, window, 400);
    advance(cx, window, 0);
    cx.update_window(window, |_, window, _| {
        assert!(
            row_bounds(window, arrival).is_some(),
            "the arrival, held while the space closed, is drawn once it has"
        );
    })
    .unwrap();
}

/// A channel's menu, opened by a right click, hangs below the point and arrives from above,
/// fading in, as every popover, menu, and tooltip arrives from the side it opened on; dismissed,
/// it stays where it rested while it fades out (`[data-exiting]`), then goes.
fn a_menu_arrives_from_its_side(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
) {
    let at = option_bounds(cx, window, "random").center();
    cx.update_window(window, |_, window, cx| {
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
    advance(cx, window, 0);
    let start = menu_bounds(cx, window).expect("the menu is drawn as it opens");
    advance(cx, window, 80);
    let midway = menu_bounds(cx, window).unwrap();
    save(cx, window, directory, "menu-arriving");
    advance(cx, window, 400);
    let rest = menu_bounds(cx, window).unwrap();
    assert_eq!(
        rest.top() - start.top(),
        px(DISTANCE),
        "the menu came from above"
    );
    assert!(
        start.top() < midway.top() && midway.top() < rest.top(),
        "the menu was not on its way halfway"
    );
    press(cx, window, "escape");
    advance(cx, window, 0);
    assert_eq!(
        menu_bounds(cx, window),
        Some(rest),
        "the dismissed menu is drawn where it rested as it starts to leave"
    );
    advance(cx, window, 80);
    assert_eq!(menu_bounds(cx, window), Some(rest), "the menu is leaving");
    save(cx, window, directory, "menu-leaving");
    advance(cx, window, 100);
    assert_eq!(
        menu_bounds(cx, window),
        None,
        "the menu has gone once it left"
    );
}

/// The pins popover, closed, fades out where it rested before it goes, as every popover does.
fn a_popover_leaves_before_it_goes(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
) {
    // The channel has no pins, which the popover says.
    let popover = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| {
            window
                .try_find_by_label(&tr::pins::none())
                .map(|element| element.bounds())
        })
        .unwrap()
    };
    click_label(cx, window, &tr::pins::show());
    // It opens on what stands in for the pins until the deployment answers.
    settle_on(cx, window, "the channel's pins", |window| {
        window.try_find_by_label(&tr::pins::none()).is_some()
    });
    settled(cx, window);
    let rest = popover(cx).expect("the pins popover opens");
    press(cx, window, "escape");
    advance(cx, window, 80);
    assert_eq!(
        popover(cx),
        Some(rest),
        "the closed popover is leaving where it rested"
    );
    save(cx, window, directory, "popover-leaving");
    advance(cx, window, 100);
    assert_eq!(popover(cx), None, "the popover has gone once it left");
}

/// The status menu's Away submenu, closed by the pointer moving to Online, fades out where it
/// was before it goes, as a menu does.
fn a_closed_submenu_fades_out(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
) {
    let hour = duration_name(DURATIONS[0]);
    // The row of the status menu named `name`: it lies within that menu, as the menu's opener and
    // the member list, which name the same status, do not. The menu is known by its own name,
    // since the submenu may open above it.
    let row = |cx: &mut HeadlessAppContext, name: &str| {
        cx.update_window(window, |_, window, _| {
            let menu = find_with_role(window, &tr::presence::menu(), Role::Menu).bounds();
            let mut rows: Vec<_> = window
                .find_all_by_label(name)
                .into_iter()
                .map(|element| element.bounds())
                .filter(|bounds| menu.contains(&bounds.center()))
                .collect();
            assert_eq!(rows.len(), 1, "the status menu has one row named {name}");
            rows.remove(0)
        })
        .unwrap()
    };
    let submenu = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| {
            window
                .try_find_by_label(&hour)
                .map(|element| element.bounds())
        })
        .unwrap()
    };
    click_label(
        cx,
        window,
        &tr::presence::change(status_name(UserOnlineStatus::Online)),
    );
    settled(cx, window);
    let away = row(cx, &status_choice(UserOnlineStatus::Away)).center();
    cx.update_window(window, |_, window, cx| window.pointer_move(away, None, cx))
        .unwrap();
    settled(cx, window);
    let rest = submenu(cx).expect("hovering Away opens its submenu");
    let online = row(cx, &status_name(UserOnlineStatus::Online)).center();
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(online, None, cx)
    })
    .unwrap();
    advance(cx, window, 80);
    assert_eq!(
        submenu(cx),
        Some(rest),
        "the closed submenu is leaving where it was"
    );
    save(cx, window, directory, "submenu-leaving");
    advance(cx, window, 100);
    assert_eq!(submenu(cx), None, "the submenu has gone once it left");
    press(cx, window, "escape");
    settled(cx, window);
    assert_eq!(menu_bounds(cx, window), None, "the status menu closed");
}

/// Where the open menu is drawn, if one is.
fn menu_bounds(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Option<Bounds<Pixels>> {
    cx.update_window(window, |_, window, _| {
        window
            .find_all_by_role(Role::Menu)
            .first()
            .map(|menu| menu.bounds())
    })
    .unwrap()
}

/// Below the large breakpoint the member list is a drawer, which slides its whole width in from
/// the inline end and, closed, slides back out before it goes.
fn the_member_drawer_slides_in_and_out(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    name: &str,
    directory: &Path,
) {
    cx.update(|cx| aspen_gpui::motion::hold_still(true, cx));
    let medium = sign_in_at(cx, io, origin, name, size(px(900.), px(720.)));
    settle(cx, medium, |window| shows_box(window, "general"));
    cx.update(|cx| aspen_gpui::motion::hold_still(false, cx));
    settled(cx, medium);

    click_label(cx, medium, &tr::show_members());
    advance(cx, medium, 0);
    let start = drawer_bounds(cx, medium).expect("the drawer is drawn as it opens");
    advance(cx, medium, 135);
    let midway = drawer_bounds(cx, medium).unwrap();
    save(cx, medium, directory, "drawer-opening");
    advance(cx, medium, 400);
    let rest = drawer_bounds(cx, medium).unwrap();
    assert_eq!(
        start.left() - rest.left(),
        rest.size.width,
        "the drawer started its width away"
    );
    assert!(
        rest.left() < midway.left() && midway.left() < start.left(),
        "the drawer was not on its way in halfway"
    );

    press(cx, medium, "escape");
    advance(cx, medium, 0);
    let leaving = drawer_bounds(cx, medium).expect("the closed drawer is drawn as it goes");
    advance(cx, medium, 135);
    let going = drawer_bounds(cx, medium).expect("the closed drawer is drawn halfway out");
    save(cx, medium, directory, "drawer-closing");
    assert!(
        leaving.left() < going.left() && going.left() < start.left(),
        "the drawer was not on its way out halfway"
    );
    advance(cx, medium, 400);
    advance(cx, medium, 0);
    assert_eq!(
        drawer_bounds(cx, medium),
        None,
        "the drawer stayed once it had slid out"
    );
}

/// On a window too narrow for two panes, an open thread is the page in its channel's place, as
/// wide as the window, with the channel and its box gone until the thread closes.
fn a_thread_is_the_page_on_one_pane(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    name: &str,
    owner: &Client,
    general: ChannelId,
    directory: &Path,
) {
    let starter = post(owner, general, "A thread read on one pane");
    let thread = block_on(owner.call(operations::open_thread(&starter)))
        .expect("opening a thread")
        .id;
    post(owner, thread, "A reply in it");
    let summary = ElementId::from(SharedString::from(format!("thread-summary-{}", thread.0)));

    cx.update(|cx| aspen_gpui::motion::hold_still(true, cx));
    let narrow = sign_in_at(cx, io, origin, name, size(px(600.), px(720.)));
    settle_on(cx, narrow, "the community's index", |window| {
        !shows_box(window, "general") && window.try_find_by_label("general").is_some()
    });
    click_option(cx, narrow, "general");
    settle_on(cx, narrow, "the thread's summary", |window| {
        shows_box(window, "general")
            && window
                .elements()
                .iter()
                .any(|element| element.path().last() == Some(&summary))
    });
    cx.update_window(narrow, |_, window, cx| {
        let found = window.find(summary.clone());
        click(window, &found, cx);
    })
    .unwrap();
    settle_on(cx, narrow, "the thread alone", |window| {
        !shows_box(window, "general") && shows_box(window, BoxOf::Thread)
    });
    save(cx, narrow, directory, "one-pane-thread");
    cx.update_window(narrow, |_, window, _| {
        let reply = message_box(window, BoxOf::Thread).unwrap().bounds();
        assert!(
            reply.left() < window.viewport_size().width / 4.,
            "the thread's box starts near the window's edge, as wide as the page: {reply:?}"
        );
    })
    .unwrap();
    click_label(cx, narrow, &tr::threads::close());
    settle_on(cx, narrow, "the channel again", |window| {
        shows_box(window, "general") && !shows_box(window, BoxOf::Thread)
    });
    cx.update(|cx| aspen_gpui::motion::hold_still(false, cx));
}

/// Where the member drawer is drawn, if it is.
fn drawer_bounds(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Option<Bounds<Pixels>> {
    cx.update_window(window, |_, window, _| {
        window
            .find_all_by_label(&tr::members_label())
            .into_iter()
            .find(|element| element.role() == Some(Role::Dialog))
            .map(|drawer| drawer.bounds())
    })
    .unwrap()
}

/// Unfolded, a category's channels drop into place.
fn a_category_unfolding_drops_its_channels_in(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
) {
    settle_on(cx, window, "Projects folded", |window| {
        listed_channel(window, "random").is_some() && listed_channel(window, "design").is_none()
    });
    cx.update_window(window, |_, window, cx| {
        let heading = find_with_role(window, "Projects", Role::Button);
        click(window, &heading, cx);
    })
    .unwrap();
    settle_on(cx, window, "Projects unfolded", |window| {
        listed_channel(window, "design").is_some()
    });
    let start = option_bounds(cx, window, "design");
    save(cx, window, directory, "unfolding-start");
    advance(cx, window, 300);
    let end = option_bounds(cx, window, "design");
    save(cx, window, directory, "unfolding-settled");
    assert_eq!(
        end.top() - start.top(),
        px(DISTANCE),
        "the channel dropped in from just above its place"
    );
}

/// A channel moved down by keyboard glides from where it was into its new place.
fn a_channel_moved_glides(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    let (design, plans) = (
        option_bounds(cx, window, "design"),
        option_bounds(cx, window, "plans"),
    );
    assert!(design.top() < plans.top(), "design comes first");
    // Pressed at once, while the row clicked holds focus, before the channel it opens hands
    // focus to its message box.
    click_option(cx, window, "design");
    cx.update_window(window, |_, window, cx| window.press("alt-down", cx))
        .unwrap();
    // The list hears of the new order through the store, on the executor's clock, so the clock
    // moves a frame at a time until the row first leaves its old place. The queries list rows in
    // the order they are drawn, so the new order shows only as the row moves.
    let started = std::time::Instant::now();
    let first = loop {
        advance(cx, window, 16);
        let top = option_bounds(cx, window, "design").top();
        if top != design.top() {
            break top;
        }
        if started.elapsed() > Duration::from_secs(30) {
            save(cx, window, directory, "unsettled");
            panic!("design did not move");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    save(cx, window, directory, "glide-start");
    advance(cx, window, 300);
    let end = option_bounds(cx, window, "design").top();
    save(cx, window, directory, "glide-settled");
    assert!(
        first > design.top() && first < end,
        "the row glided down to its place rather than jumping: from {:?}, {first:?}, {end:?}",
        design.top()
    );
    assert_eq!(end, plans.top(), "it settled where plans was");
}

/// A reaction added to a message on screen pops in, swelling to its height halfway and back,
/// and its count pops as it grows (`Reactions.tsx`'s `fresh` and `useGrowthKey`).
fn a_reaction_pops_in_and_its_count_pops_as_it_grows(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    guest: &Client,
    general: ChannelId,
    directory: &Path,
) {
    click_option(cx, window, "general");
    settle(cx, window, |window| shows_box(window, "general"));
    let message = post(guest, general, "Reacted to while shown");
    settle_on(cx, window, "the message", |window| {
        row_bounds(window, message).is_some()
    });
    settled(cx, window);
    let react = |who: &Client| {
        block_on(who.call(operations::add_reaction(&message, &"🎈".to_owned()))).expect("reacting");
    };

    react(guest);
    settle_on(cx, window, "the chip", |window| {
        window.try_find_by_label(&tr::react_with("🎈")).is_some()
    });
    let chip = bounds_of(cx, window, &tr::react_with("🎈"));
    let start = drawn_scale(cx, window, chip);
    advance(cx, window, SLOW / 2);
    let height = drawn_scale(cx, window, chip);
    save(cx, window, directory, "chip-popping");
    advance(cx, window, SLOW);
    let end = drawn_scale(cx, window, chip);
    assert!(
        (start - 1.).abs() < 0.01 && (end - 1.).abs() < 0.01,
        "the chip pops from and back to its size: {start}, {end}"
    );
    assert!(
        (height - POP).abs() < 0.02,
        "the chip swelled to {POP} halfway: {height}"
    );

    react(owner);
    settle_on(cx, window, "the count growing", |window| {
        window
            .try_find_by_label(&tr::you_reacted_with("🎈"))
            .is_some()
    });
    let count = cx
        .update_window(window, |_, window, _| {
            let id = ElementId::NamedInteger("reaction-count".into(), 0);
            let row = ElementId::Name(format!("message-{message}").into());
            window
                .elements()
                .into_iter()
                .find(|element| element.path().last() == Some(&id) && element.path().contains(&row))
                .expect("the chip's count is drawn")
                .bounds()
        })
        .unwrap();
    advance(cx, window, SLOW / 2);
    let swollen = ink(cx, window, count);
    save(cx, window, directory, "count-popping");
    advance(cx, window, SLOW);
    let rest = ink(cx, window, count);
    // The count's ink grows with its area, by the square of its scale.
    assert!(
        swollen > rest * 1.2,
        "the count swelled as it grew: {swollen} at its height, {rest} at rest"
    );
}

/// A mention badge pops as its count grows while it is drawn, the first tag included
/// (`MentionBadge.tsx`).
fn a_mention_badge_pops_as_it_grows(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    guest: &Client,
    general: ChannelId,
    directory: &Path,
) {
    let community = block_on(owner.call(operations::get_channel(&general)))
        .expect("reading general")
        .community
        .expect("general is in a community");
    let news = block_on(owner.call(operations::create_channel(&request(json!({
        "community": community, "name": "news", "sortIndex": 9, "ty": "text",
    })))))
    .expect("making a channel")
    .id;
    let row = |window: &Window| {
        window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|row| row.label().is_some_and(|label| label.starts_with("news")))
            .map(|row| row.bounds())
    };
    settle_on(cx, window, "news listed", |window| row(window).is_some());
    settled(cx, window);
    let me = owner.session().expect("the owner is signed in").user_id;
    post(guest, news, &format!("<@{}> look", me.0));
    settle_on(cx, window, "the badge", |window| {
        row(window).is_some_and(|row| badge_scale(window, row).is_some())
    });
    let row = cx
        .update_window(window, |_, window, _| row(window).unwrap())
        .unwrap();
    let scale = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| {
            badge_scale(window, row).expect("the badge is drawn")
        })
        .unwrap()
    };
    let start = scale(cx);
    advance(cx, window, SLOW / 2);
    let height = scale(cx);
    save(cx, window, directory, "badge-popping");
    advance(cx, window, SLOW);
    let end = scale(cx);
    assert!(
        (start - 1.).abs() < 0.01 && (end - 1.).abs() < 0.01,
        "the badge pops from and back to its size: {start}, {end}"
    );
    assert!(
        (height - POP).abs() < 0.02,
        "the badge swelled to {POP} halfway: {height}"
    );
}

/// How large the mention badge within `row` is drawn against its laid-out height of 18 pixels:
/// the pill drawn there, rounded at its ends.
fn badge_scale(window: &Window, row: Bounds<Pixels>) -> Option<f32> {
    let factor = window.scale_factor();
    let row = row.dilate(px(4.));
    window.painted_quads().iter().find_map(|quad| {
        let bounds = scaled_to_pixels(quad.bounds, factor);
        let height = f32::from(bounds.size.height);
        let pill = (14. ..26.).contains(&height)
            && quad.corner_radii.top_left.0 / factor >= height / 2. - 0.5;
        (pill && bounds.is_contained_within(&row)).then_some(height / 18.)
    })
}

/// A file attached grows into place in the tray, from a little smaller, fading in
/// (`Composer.tsx`'s `motion-grow`). It is taken off again after.
fn a_file_attached_grows_in(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
) {
    let notes = directory.join("notes.txt");
    std::fs::write(&notes, "Notes to attach\n").unwrap();
    let over = cx
        .update_window(window, |_, window, _| {
            let composer = message_box(window, "general").unwrap().bounds();
            point(composer.center().x, composer.origin.y - px(200.))
        })
        .unwrap();
    for event in [
        FileDropEvent::Entered {
            position: over,
            paths: ExternalPaths(vec![notes.clone()].into()),
        },
        FileDropEvent::Submit { position: over },
    ] {
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(PlatformInput::FileDrop(event), cx);
        })
        .unwrap();
    }
    let item = |window: &Window| {
        window
            .elements()
            .into_iter()
            .find(|element| {
                matches!(
                    element.path().last(),
                    Some(ElementId::Name(name)) if name.starts_with("pending-attachment-")
                )
            })
            .map(|element| element.bounds())
    };
    settle_on(cx, window, "the file in the tray", |window| {
        item(window).is_some()
    });
    let bounds = cx
        .update_window(window, |_, window, _| item(window).unwrap())
        .unwrap();
    advance(cx, window, BASE / 10);
    let early = drawn_scale(cx, window, bounds);
    save(cx, window, directory, "file-growing");
    advance(cx, window, BASE * 2);
    let end = drawn_scale(cx, window, bounds);
    assert!(
        early > ZOOM && early < 0.99,
        "the file was growing in from {ZOOM} a tenth of the way: {early}"
    );
    assert!((end - 1.).abs() < 0.01, "the file grew to its size: {end}");
    click_label(cx, window, &tr::remove_attachment("notes.txt"));
    settle_on(cx, window, "the tray empty", |window| {
        item(window).is_none()
    });
    settled(cx, window);
}

/// How much wider than `laid_out` the widest quad painted about it is: 1 at rest, more while
/// it is drawn scaled up, less scaled down. Only a quad within a fifth of its size of it counts,
/// so what is drawn around it does not.
fn drawn_scale(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    laid_out: Bounds<Pixels>,
) -> f32 {
    cx.update_window(window, |_, window, _| {
        let factor = window.scale_factor();
        let reach = laid_out.dilate(laid_out.size.width.min(laid_out.size.height) * 0.2);
        window
            .painted_quads()
            .iter()
            .map(|quad| scaled_to_pixels(quad.bounds, factor))
            .filter(|bounds| bounds.is_contained_within(&reach))
            .map(|bounds| bounds.size.width / laid_out.size.width)
            .fold(0., f32::max)
    })
    .unwrap()
}

fn scaled_to_pixels(bounds: Bounds<ScaledPixels>, factor: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            px(bounds.origin.x.0 / factor),
            px(bounds.origin.y.0 / factor),
        ),
        size: size(
            px(bounds.size.width.0 / factor),
            px(bounds.size.height.0 / factor),
        ),
    }
}

/// How much ink is drawn within `bounds` and a little either side: each pixel's difference in
/// lightness from the first, which is the ground the text is drawn on, summed. Text drawn
/// larger covers more.
fn ink(cx: &mut HeadlessAppContext, window: AnyWindowHandle, bounds: Bounds<Pixels>) -> f32 {
    let image = cx.capture_screenshot(window).unwrap();
    let width = cx
        .update_window(window, |_, window, _| window.viewport_size().width)
        .unwrap();
    let scale = image.width() as f32 / f32::from(width);
    let at = |pixels: Pixels| (f32::from(pixels) * scale).max(0.) as u32;
    let (left, top) = (at(bounds.left() - px(3.)), at(bounds.top()));
    let (right, bottom) = (
        at(bounds.right() + px(3.)).min(image.width()),
        at(bounds.bottom()).min(image.height()),
    );
    let lightness = |x: u32, y: u32| {
        let [r, g, b, _] = image.get_pixel(x, y).0.map(f32::from);
        (r + g + b) / (3. * 255.)
    };
    let ground = lightness(left, top);
    (top..bottom)
        .flat_map(|y| (left..right).map(move |x| (x, y)))
        .map(|(x, y)| (lightness(x, y) - ground).abs())
        .sum()
}

/// Where the device reduces motion, an arrival fades in where it belongs, travelling nowhere.
fn reduced_motion_fades_in_place(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    guest: &Client,
    general: ChannelId,
    directory: &Path,
) {
    click_option(cx, window, "general");
    settle(cx, window, |window| shows_box(window, "general"));
    settled(cx, window);
    cx.update(|cx| cx.set_global(SystemReducedMotion(true)));
    let message = post(guest, general, "Arriving with motion reduced");
    settle_on(cx, window, "the arrival", |window| {
        row_bounds(window, message).is_some()
    });
    let start = top_of(cx, window, message);
    save(cx, window, directory, "reduced-start");
    advance(cx, window, 300);
    assert_eq!(
        top_of(cx, window, message),
        start,
        "the arrival travelled nowhere"
    );
    cx.update(|cx| cx.set_global(SystemReducedMotion(false)));
    settled(cx, window);
}

/// At twice the speed an arrival has settled by half the time.
fn the_speed_scales_the_motion(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    guest: &Client,
    general: ChannelId,
) {
    block_on(owner.call(operations::update_preferences(
        &"@me".to_owned(),
        &request(json!({ "look.motionSpeed": 2 })),
    )))
    .expect("setting the speed");
    let started = std::time::Instant::now();
    while cx.update(|cx| aspen_gpui::motion::Motion::of(cx).speed) != 2. {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the speed did not arrive"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    settled(cx, window);
    let message = post(guest, general, "Arriving at twice the speed");
    settle_on(cx, window, "the arrival", |window| {
        row_bounds(window, message).is_some()
    });
    let start = top_of(cx, window, message);
    advance(cx, window, 110);
    let end = top_of(cx, window, message);
    assert_eq!(
        start - end,
        px(DISTANCE),
        "settled in 110ms at twice the speed"
    );
}

/// Moves the executor's clock on by `milliseconds` and draws a frame.
fn advance(cx: &mut HeadlessAppContext, window: AnyWindowHandle, milliseconds: u64) {
    cx.advance_clock(Duration::from_millis(milliseconds));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

/// Lets whatever moves come to rest.
fn settled(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    for _ in 0..5 {
        advance(cx, window, 400);
    }
}

fn click_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    cx.update_window(window, |_, window, cx| {
        let found = window.find_by_label(label);
        click(window, &found, cx);
    })
    .unwrap();
}

/// The row of the list named `name`, alone or before what it says of itself ("design, 2 unread").
fn option(window: &Window, name: &str) -> ElementSnapshot {
    let marked = format!("{name}, ");
    let mut found: Vec<_> = window
        .find_all_by_role(Role::Link)
        .into_iter()
        .filter(|row| {
            row.label()
                .is_some_and(|label| label == name || label.starts_with(&marked))
        })
        .collect();
    assert_eq!(found.len(), 1, "one row is named {name}");
    found.remove(0)
}

fn click_option(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    cx.update_window(window, |_, window, cx| {
        let row = option(window, name);
        click(window, &row, cx);
    })
    .unwrap();
}

fn option_bounds(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    name: &str,
) -> Bounds<Pixels> {
    cx.update_window(window, |_, window, _| option(window, name).bounds())
        .unwrap()
}

fn bounds_of(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) -> Bounds<Pixels> {
    cx.update_window(window, |_, window, _| {
        let found: ElementSnapshot = window.find_by_label(label);
        found.bounds()
    })
    .unwrap()
}

fn top_of(cx: &mut HeadlessAppContext, window: AnyWindowHandle, message: MessageId) -> Pixels {
    cx.update_window(window, |_, window, _| {
        row_bounds(window, message)
            .expect("the message is drawn")
            .top()
    })
    .unwrap()
}

/// The bounds of the row of `message`, as the list draws it.
fn row_bounds(window: &Window, message: MessageId) -> Option<Bounds<Pixels>> {
    let id = ElementId::Name(format!("message-{message}").into());
    window
        .elements()
        .into_iter()
        .find(|element| element.path().last() == Some(&id))
        .map(|element| element.bounds())
}

fn post(author: &Client, channel: ChannelId, content: &str) -> MessageId {
    match block_on(author.call(operations::create_message(
        &channel,
        &request(json!({ "content": content })),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("the message was held"),
    }
}

fn request<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}
