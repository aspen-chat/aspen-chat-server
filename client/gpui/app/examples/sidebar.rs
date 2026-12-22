//! Drives the community rail and the channel list headlessly against a running deployment,
//! checking what each change leaves on the deployment and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example sidebar -- http://127.0.0.1:18700 <directory>`.
//! Registers two accounts, so the deployment must allow registration without an invite. A
//! development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::CommunityInclude;
use aspen_client_api::operations;
use aspen_client_api::operations::{CreateMessageAnswer, GetCommunityQuery};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_core::rail::folder_key;
use aspen_client_io::Io;
use aspen_wire::{CategoryId, ChannelId, CommunityId, MessageId};
use futures::executor::block_on;
use gpui_kit::base::LayoutDirection;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use support::drive::{
    click, click_label, find_with_role, linger, listed_channel, save, shows_box, sign_in, type_into,
};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times out
/// saves the screen as `failed.png` and names the rows of both lists, to show where it stopped.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = std::time::Instant::now();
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
        if started.elapsed() > Duration::from_secs(20) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            let rows = cx
                .update_window(window, |_, window, _| row_labels(window))
                .unwrap();
            panic!("the screen did not settle; its rows are {rows:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The id of the folder the drive seeds on the rail.
const GAMES: &str = "games";

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &name, &other);
    // One session each for every request, so the drive stays within the deployment's limit of
    // sign-ins.
    let owner = support::signed_in(&io, &origin, &name);
    let guest = support::signed_in(&io, &origin, &other);
    let seeds = seed_sidebar(&owner, &guest, seeded.channel);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &name);
    // The first community on the rail is the one seeded; choosing it shows where it lands.
    settle(&mut cx, window, |window| {
        option_starting(window, &seeds.main_name).is_some()
    });
    click_option(&mut cx, window, &seeds.main_name);
    settle(&mut cx, window, |window| shows_box(window, "general"));
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    linger(&mut cx, window, Duration::from_secs(2));
    save(&mut cx, window, &directory, "home");

    // What the store holds reaches each row's name: a tag counted on an unread channel, a muted
    // channel said muted though it holds unread messages, a collapsed category said collapsed,
    // and the folder said open, its communities after it.
    cx.update_window(window, |_, window, _| {
        let rows = row_labels(window);
        let design = tr::with_mentions(tr::unread_label("design"), tr::mentions(1));
        let delta = tr::with_mentions(tr::unread_label("Delta"), tr::mentions(1));
        let folder = tr::folders::label_open("Games", 2);
        for label in [&design, &tr::muted_label("announcements"), &delta, &folder] {
            assert!(rows.contains(label), "no row {label} among {rows:?}");
        }
        assert_eq!(
            find_with_role(window, "Archive", Role::Button).expanded(),
            Some(false)
        );
        assert!(listed_channel(window, "old-news").is_none());
        assert_eq!(
            find_with_role(window, "Projects", Role::Button).expanded(),
            Some(true)
        );
        assert_eq!(window.find_by_label(&folder).expanded(), Some(true));
    })
    .unwrap();

    expanding_a_category(&mut cx, window, &owner, &seeds, &directory);
    marking_unread(&mut cx, window, &owner, &seeds, &directory);
    the_category_menu(&mut cx, window, &owner, &seeds, &directory);
    moving_a_channel_by_keyboard(&mut cx, window, &owner, &seeds);
    carrying_a_channel_by_its_handle(&mut cx, window, &owner, &seeds);
    tabbing_into_a_channel_row(&mut cx, window, &owner, &seeds);
    arranging_the_rail(&mut cx, window, &owner, &seeds, &directory);
    carrying_a_community_by_its_handle(&mut cx, window, &owner, &seeds, &directory);
    resizing_the_pane(&mut cx, window, &directory);
    one_pane_channel_menu(&mut cx, window, &directory);
}

/// What `seed_sidebar` adds to the seeded community and around it.
struct Seeds {
    main: CommunityId,
    main_name: String,
    archive: CategoryId,
    projects: CategoryId,
    design: ChannelId,
    design_newest: MessageId,
    alpha: CommunityId,
    beta: CommunityId,
    delta: CommunityId,
}

/// Gives the community `general` is in two categories, Projects (a text and a voice channel) and
/// Archive (collapsed), and a muted channel of its own; has `guest` post in two of them, tagging
/// the owner in one; and makes three more communities, two in a folder on the owner's rail and a
/// third of the guest's, where they tag the owner.
fn seed_sidebar(owner: &Client, guest: &Client, general: ChannelId) -> Seeds {
    let me = block_on(owner.call(operations::get_user(&"@me".to_owned())))
        .expect("reading the owner")
        .id;
    let community = block_on(owner.call(operations::get_channel(&general)))
        .expect("reading general")
        .community
        .expect("general is in a community");
    let main_name = block_on(owner.call(operations::get_community(
        &community,
        &GetCommunityQuery::default(),
    )))
    .expect("reading the community")
    .data
    .name;
    let category = |name: &str, sort: i32| {
        block_on(owner.call(operations::create_category(
            &community,
            &request(json!({ "name": name, "sortIndex": sort })),
        )))
        .expect("making a category")
        .id
    };
    let projects = category("Projects", 0);
    let archive = category("Archive", 1);
    let channel = |name: &str, ty: &str, sort: i32, parent: Option<CategoryId>| {
        block_on(owner.call(operations::create_channel(&request(json!({
            "community": community, "name": name, "sortIndex": sort, "ty": ty,
            "parentCategory": parent,
        })))))
        .expect("making a channel")
        .id
    };
    let announcements = channel("announcements", "text", 2, None);
    let design = channel("design", "text", 0, Some(projects));
    channel("lounge", "voice", 1, Some(projects));
    channel("old-news", "text", 0, Some(archive));

    for line in ["The mockups are up.", "Two layouts to choose from."] {
        post(guest, design, line);
    }
    let design_newest = post(guest, design, &format!("<@{}> which do you prefer?", me.0));
    for line in ["Release on Friday.", "Notes to follow."] {
        post(guest, announcements, line);
    }
    block_on(owner.call(operations::mute_channel(
        &announcements,
        &request(json!({})),
    )))
    .expect("muting announcements");
    block_on(owner.call(operations::collapse_category(&archive))).expect("collapsing Archive");

    let make = |name: &str| {
        block_on(owner.call(operations::create_community(
            &Default::default(),
            &request(json!({ "name": name })),
        )))
        .expect("making a community")
        .record
        .id
    };
    let alpha = make("Alpha Squad");
    let beta = make("Beta Testers");
    // The guest makes the third, since the deployment lets an account make three communities at
    // once and the owner has made as many.
    let delta = block_on(guest.call(operations::create_community(
        &Default::default(),
        &request(json!({ "name": "Delta" })),
    )))
    .expect("making Delta")
    .record;
    let delta_general = support::default_channel(&delta);
    let delta = delta.id;
    let invite = block_on(guest.call(operations::create_invite(&delta, &request(json!({})))))
        .expect("inviting");
    block_on(owner.call(operations::join_community(
        &delta,
        &Default::default(),
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining Delta");
    post(guest, delta_general, &format!("<@{}> welcome aboard", me.0));

    let folder = |members: [CommunityId; 2]| {
        json!([{
            "id": GAMES, "name": "Games", "color": "violet", "open": true,
            "members": members.map(rail_key),
        }])
    };
    block_on(owner.call(operations::update_preferences(
        &"@me".to_owned(),
        &request(json!({
            "rail.order": [rail_key(community), folder_key(GAMES), rail_key(delta)],
            "rail.folders": folder([alpha, beta]),
        })),
    )))
    .expect("arranging the rail");
    Seeds {
        main: community,
        main_name,
        archive,
        projects,
        design,
        design_newest,
        alpha,
        beta,
        delta,
    }
}

/// A community's key on the rail of its own deployment: its bare id.
fn rail_key(community: CommunityId) -> String {
    aspen_client_core::rail::rail_key(None, &community.0.to_string())
}

/// A request as JSON names its fields, so the drive lists only those it sets.
fn request<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn post(author: &Client, channel: ChannelId, content: &str) -> MessageId {
    match block_on(author.call(operations::create_message(
        &channel,
        &request(json!({ "content": content })),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("a message was held"),
    }
}

/// What the rows of the rail and the channel list are named, top to bottom.
fn row_labels(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::Link)
        .iter()
        .filter_map(|row| row.label().map(str::to_owned))
        .collect()
}

/// The one row of a list (the rail or the channel list) whose name is `name`, said as it is or
/// followed by its marks (`, unread`, a count of tags).
fn option_starting(window: &Window, name: &str) -> Option<ElementSnapshot> {
    let marked = format!("{name}, ");
    let mut found: Vec<_> = window
        .find_all_by_role(Role::Link)
        .into_iter()
        .filter(|row| {
            row.label()
                .is_some_and(|label| label == name || label.starts_with(&marked))
        })
        .collect();
    assert!(found.len() <= 1, "more than one row is named {name}");
    found.pop()
}

fn click_option(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    cx.update_window(window, |_, window, cx| {
        let row = option_starting(window, name).unwrap_or_else(|| panic!("no row {name}"));
        click(window, &row, cx);
    })
    .unwrap();
}

fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
}

/// Runs the app, real time passing, until the deployment holds what `holds` looks for, as `read`
/// reads it.
fn until_held<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut read: impl FnMut() -> T,
    holds: impl Fn(&T) -> bool,
) -> T {
    let started = std::time::Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(100));
        let value = read();
        if holds(&value) {
            return value;
        }
        if started.elapsed() > Duration::from_secs(20) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            panic!("the deployment never held {what}");
        }
    }
}

/// The categories of `community` the owner has collapsed.
fn collapsed(owner: &Client, community: CommunityId) -> Vec<CategoryId> {
    let query = GetCommunityQuery {
        include: Some(vec![CommunityInclude::Collapses]),
    };
    block_on(owner.call(operations::get_community(&community, &query)))
        .expect("reading the collapses")
        .included
        .category_collapses
        .unwrap_or_default()
        .into_iter()
        .map(|collapse| collapse.category)
        .collect()
}

fn preferences(owner: &Client) -> serde_json::Map<String, Value> {
    block_on(owner.call(operations::get_preferences(&"@me".to_owned())))
        .expect("reading the preferences")
        .values
}

/// The folders of the owner's rail, each as its id, name, whether it is open, and its members.
fn folders(owner: &Client) -> Vec<(String, String, bool, Vec<String>)> {
    let values = preferences(owner);
    values
        .get("rail.folders")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|folder| {
            (
                folder["id"].as_str().unwrap().to_owned(),
                folder["name"].as_str().unwrap_or_default().to_owned(),
                folder["open"] == Value::Bool(true),
                folder["members"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|member| member.as_str().unwrap().to_owned())
                    .collect(),
            )
        })
        .collect()
}

fn rail_order(owner: &Client) -> Vec<String> {
    preferences(owner)
        .get("rail.order")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|key| key.as_str().unwrap().to_owned())
        .collect()
}

/// Expanding a collapsed category shows its channels and follows the account to the deployment;
/// collapsing it again from the keyboard does too.
fn expanding_a_category(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    directory: &Path,
) {
    cx.update_window(window, |_, window, cx| {
        let archive = find_with_role(window, "Archive", Role::Button);
        click(window, &archive, cx);
    })
    .unwrap();
    settle(cx, window, |window| {
        listed_channel(window, "old-news").is_some()
    });
    until_held(
        cx,
        window,
        "Archive expanded",
        || collapsed(owner, seeds.main),
        |held| !held.contains(&seeds.archive),
    );
    save(cx, window, directory, "category-expanded");
    // The toggle took focus with the click; Enter folds it again.
    press(cx, window, "enter");
    settle(cx, window, |window| {
        listed_channel(window, "old-news").is_none()
    });
    until_held(
        cx,
        window,
        "Archive collapsed",
        || collapsed(owner, seeds.main),
        |held| held.contains(&seeds.archive),
    );
}

/// A channel read to its end is marked unread from its menu, which moves the read position on
/// the deployment back from the newest message and marks the row again.
fn marking_unread(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    directory: &Path,
) {
    click_option(cx, window, "design");
    settle(cx, window, |window| shows_box(window, "design"));
    let read = |owner: &Client| {
        block_on(owner.call(operations::get_read_state(&seeds.design)))
            .expect("reading design's read position")
            .last_read
    };
    until_held(
        cx,
        window,
        "design read to its newest message",
        || read(owner),
        |last| *last == seeds.design_newest,
    );
    click_option(cx, window, "general");
    settle(cx, window, |window| shows_box(window, "general"));
    click_label(cx, window, &tr::mute::options("design"));
    settle(cx, window, |window| {
        window.try_find_by_label(&tr::mark_unread()).is_some()
    });
    save(cx, window, directory, "channel-menu");
    click_label(cx, window, &tr::mark_unread());
    // Unread from its newest message, which tags the reader, so the tag counts again.
    let marked = tr::with_mentions(tr::unread_label("design"), tr::mentions(1));
    settle(cx, window, |window| {
        window.try_find_by_label(&marked).is_some()
    });
    until_held(
        cx,
        window,
        "design marked unread",
        || read(owner),
        |last| *last < seeds.design_newest,
    );
    save(cx, window, directory, "marked-unread");
}

/// The category menu folds every category at once and unfolds them again, each on the
/// deployment.
fn the_category_menu(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    directory: &Path,
) {
    click_label(cx, window, &tr::mute::options("Projects"));
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::context_menu::collapse_all())
            .is_some()
    });
    save(cx, window, directory, "category-menu");
    click_label(cx, window, &tr::context_menu::collapse_all());
    until_held(
        cx,
        window,
        "every category collapsed",
        || collapsed(owner, seeds.main),
        |held| held.contains(&seeds.projects) && held.contains(&seeds.archive),
    );
    settle(cx, window, |window| {
        find_with_role(window, "Projects", Role::Button).expanded() == Some(false)
    });
    save(cx, window, directory, "categories-collapsed");
    click_label(cx, window, &tr::mute::options("Projects"));
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::context_menu::expand_all())
            .is_some()
    });
    click_label(cx, window, &tr::context_menu::expand_all());
    until_held(
        cx,
        window,
        "every category expanded",
        || collapsed(owner, seeds.main),
        Vec::is_empty,
    );
    settle(cx, window, |window| {
        listed_channel(window, "old-news").is_some()
    });
}

/// The names of the seeded community's channels outside every category, in their order.
fn top_level(owner: &Client, seeds: &Seeds) -> Vec<String> {
    let mut channels: Vec<_> =
        block_on(owner.call(operations::list_community_channels(&seeds.main)))
            .expect("listing the channels")
            .data
            .into_iter()
            .filter(|channel| channel.parent_category.is_none())
            .collect();
    channels.sort_by_key(|channel| (channel.sort_index, channel.id));
    channels.into_iter().map(|channel| channel.name).collect()
}

/// Alt+Down moves the focused channel past the one below it, as a drag would.
fn moving_a_channel_by_keyboard(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
) {
    let top_level = || top_level(owner, seeds);
    // The deployment may give a community channels of its own beside those the drive made, so
    // the order expected is the one read, with random and the channel after it swapped.
    let mut expected = top_level();
    let at = expected
        .iter()
        .position(|name| name == "random")
        .expect("random is outside every category");
    assert!(at + 1 < expected.len(), "a channel follows random");
    expected.swap(at, at + 1);
    click_option(cx, window, "random");
    press(cx, window, "alt-down");
    until_held(cx, window, "random moved down one", top_level, |names| {
        names == &expected
    });
    // One press is one move: nothing follows it once the list has heard of the first.
    linger(cx, window, Duration::from_millis(1500));
    assert_eq!(top_level(), expected, "one Alt+Down moved random once");
    let before = top_level();
    press(cx, window, "alt-up");
    let mut back = before;
    back.swap(at, at + 1);
    until_held(cx, window, "random moved back up one", top_level, |names| {
        names == &back
    });
    linger(cx, window, Duration::from_millis(1500));
    assert_eq!(top_level(), back, "one Alt+Up moved random once");
}

/// A channel's drag handle picks it up, as a screen reader presses it: the arrows alone then move
/// it until Enter puts it down, after which they move focus again. The a11y driver hears what each
/// says.
fn carrying_a_channel_by_its_handle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
) {
    let top_level = || top_level(owner, seeds);
    let mut expected = top_level();
    let at = expected
        .iter()
        .position(|name| name == "random")
        .expect("random is outside every category");
    assert!(at > 0, "a channel precedes random");
    expected.swap(at - 1, at);
    click_label(cx, window, &tr::drag_channel("random"));
    linger(cx, window, Duration::from_millis(300));
    press(cx, window, "up");
    until_held(cx, window, "random carried up one", top_level, |names| {
        names == &expected
    });
    // Alt with an arrow moves a row carried as it moves one not carried: once.
    let carried = top_level();
    press(cx, window, "alt-down");
    let mut down_one = carried.clone();
    down_one.swap(at - 1, at);
    until_held(
        cx,
        window,
        "random carried down one by Alt+Down",
        top_level,
        |names| names == &down_one,
    );
    linger(cx, window, Duration::from_millis(1500));
    assert_eq!(
        top_level(),
        down_one,
        "one Alt+Down moved the carried row once"
    );
    press(cx, window, "up");
    until_held(
        cx,
        window,
        "random carried up one again",
        top_level,
        |names| names == &expected,
    );
    linger(cx, window, Duration::from_millis(300));
    press(cx, window, "enter");
    linger(cx, window, Duration::from_millis(300));
    press(cx, window, "down");
    linger(cx, window, Duration::from_millis(500));
    assert_eq!(
        top_level(),
        expected,
        "Down after Enter moves focus, not the channel"
    );
}

/// Whether focus is on the element named `label` itself, or on the channel row named `label`.
fn focus_on(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        let row = option_starting(window, label);
        let found = row.or_else(|| window.try_find_by_label(label));
        found.is_some_and(|found| found.focused_itself() == Some(true))
    })
    .unwrap()
}

/// A channel's row is the list's one stop of Tab, and its options are a stop only while focus is
/// in it, as a channel's messages are: Tab goes from the row to its options and on out of the
/// list, past the next row and its options, Shift+Tab comes back to the row, and Down from the
/// options goes to the next row.
fn tabbing_into_a_channel_row(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
) {
    let names = top_level(owner, seeds);
    let at = names
        .iter()
        .position(|name| name == "random")
        .expect("random is outside every category");
    let next = names.get(at + 1).expect("a channel follows random").clone();
    let step = |cx: &mut HeadlessAppContext, key: &str| {
        press(cx, window, key);
        linger(cx, window, Duration::from_millis(300));
    };
    click_option(cx, window, "random");
    linger(cx, window, Duration::from_millis(300));
    assert!(focus_on(cx, window, "random"), "a pressed row holds focus");
    step(cx, "tab");
    assert!(
        focus_on(cx, window, &tr::mute::options("random")),
        "Tab from a row goes to its options"
    );
    step(cx, "tab");
    for passed in [next.clone(), tr::mute::options(&next)] {
        assert!(
            !focus_on(cx, window, &passed),
            "Tab from a row's options went on to {passed}, not out of the list"
        );
    }
    step(cx, "shift-tab");
    assert!(
        focus_on(cx, window, "random"),
        "Shift+Tab from past the list comes back to the row it was in"
    );
    step(cx, "tab");
    step(cx, "down");
    assert!(
        focus_on(cx, window, &next),
        "Down from a row's options goes to the next row"
    );
}

/// Steps a community into the folder below it and out again from the keyboard, closes the
/// folder, drags a community onto another to make a folder, renames a folder, and ungroups one,
/// each followed to the account's preferences.
fn arranging_the_rail(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    directory: &Path,
) {
    let (main, alpha, beta, delta) = (
        rail_key(seeds.main),
        rail_key(seeds.alpha),
        rail_key(seeds.beta),
        rail_key(seeds.delta),
    );
    let games = folder_key(GAMES);

    click_option(cx, window, &seeds.main_name);
    press(cx, window, "alt-down");
    until_held(
        cx,
        window,
        "the community stepped into the folder below it",
        || folders(owner),
        |held| {
            held.iter()
                .any(|folder| folder.3 == [main.clone(), alpha.clone(), beta.clone()])
        },
    );
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "rail-stepped-in");
    press(cx, window, "alt-up");
    until_held(
        cx,
        window,
        "the community stepped back out",
        || (rail_order(owner), folders(owner)),
        |(order, held)| {
            order.first() == Some(&main)
                && held
                    .iter()
                    .any(|folder| folder.3 == [alpha.clone(), beta.clone()])
        },
    );

    click_option(cx, window, "Games folder");
    until_held(
        cx,
        window,
        "the folder closed",
        || folders(owner),
        |held| held.iter().any(|folder| folder.0 == GAMES && !folder.2),
    );
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::folders::label("Games", 2))
            .is_some()
    });
    save(cx, window, directory, "folder-closed");

    // Delta dropped on the middle of the seeded community makes a folder of the two.
    cx.update_window(window, |_, window, cx| {
        let from = option_starting(window, "Delta")
            .expect("Delta's row")
            .bounds();
        let onto = option_starting(window, &seeds.main_name)
            .expect("the seeded community's row")
            .bounds();
        window.drag(from.center(), onto.center(), cx);
    })
    .unwrap();
    let made = until_held(
        cx,
        window,
        "a folder of Delta and the seeded community",
        || folders(owner),
        |held| {
            held.iter()
                .any(|folder| folder.3.contains(&main) && folder.3.contains(&delta))
        },
    );
    let made = made
        .into_iter()
        .find(|folder| folder.3.contains(&main))
        .unwrap();
    assert!(
        rail_order(owner).contains(&folder_key(&made.0)),
        "the new folder is on the rail"
    );
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::folders::options(tr::folders::untitled()))
            .is_some()
    });
    save(cx, window, directory, "folder-made");

    click_label(cx, window, &tr::folders::options(tr::folders::untitled()));
    settle(cx, window, |window| {
        window.try_find_by_label(&tr::folders::rename()).is_some()
    });
    save(cx, window, directory, "folder-menu");
    click_label(cx, window, &tr::folders::rename());
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::folders::name_label())
            .is_some()
    });
    type_into(cx, window, &tr::folders::name_label(), "  Work  ");
    save(cx, window, directory, "folder-renaming");
    press(cx, window, "enter");
    until_held(
        cx,
        window,
        "the folder renamed, trimmed",
        || folders(owner),
        |held| {
            held.iter()
                .any(|folder| folder.0 == made.0 && folder.1 == "Work")
        },
    );
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::folders::options("Work"))
            .is_some()
    });

    click_label(cx, window, &tr::folders::options("Work"));
    settle(cx, window, |window| {
        window.try_find_by_label(&tr::folders::ungroup()).is_some()
    });
    click_label(cx, window, &tr::folders::ungroup());
    until_held(
        cx,
        window,
        "the folder ungrouped",
        || (rail_order(owner), folders(owner)),
        |(order, held)| {
            held.iter().all(|folder| folder.0 != made.0)
                && order.contains(&main)
                && order.contains(&delta)
                && order.contains(&games)
        },
    );
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::folders::options("Work"))
            .is_none()
    });
    save(cx, window, directory, "rail-arranged");
}

/// Presses a community's drag handle on the rail, as a screen reader does, moves the community a
/// place with an arrow, puts it down with Enter, after which an arrow moves focus and not the
/// community, each followed to the account's rail order.
fn carrying_a_community_by_its_handle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    directory: &Path,
) {
    let order = rail_order(owner);
    let games = folder_key(GAMES);
    // A community beside another on the rail, so a step moves it past that one rather than into
    // a folder.
    let (name, at, step) = [
        (seeds.main_name.as_str(), rail_key(seeds.main)),
        ("Delta", rail_key(seeds.delta)),
    ]
    .into_iter()
    .find_map(|(name, key)| {
        let at = order.iter().position(|held| *held == key)?;
        let community_at = |to: usize| order.get(to).is_some_and(|held| *held != games);
        if at > 0 && community_at(at - 1) {
            Some((name, at, "up"))
        } else if community_at(at + 1) {
            Some((name, at, "down"))
        } else {
            None
        }
    })
    .unwrap_or_else(|| panic!("two communities side by side on the rail in {order:?}"));
    let mut expected = order.clone();
    expected.swap(at, if step == "up" { at - 1 } else { at + 1 });

    click_label(cx, window, &tr::drag_community(name));
    linger(cx, window, Duration::from_millis(300));
    press(cx, window, step);
    until_held(
        cx,
        window,
        "the community carried a place",
        || rail_order(owner),
        |held| held == &expected,
    );
    save(cx, window, directory, "rail-carried");
    press(cx, window, "enter");
    linger(cx, window, Duration::from_millis(300));
    press(cx, window, if step == "up" { "down" } else { "up" });
    linger(cx, window, Duration::from_millis(500));
    assert_eq!(
        rail_order(owner),
        expected,
        "an arrow after Enter moves focus, not the community"
    );
}

/// The channel list's edge widens and narrows from the keyboard, its arrows following the
/// reading direction, and returns to its default width on Enter.
fn resizing_the_pane(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    let edge = tr::layout::resize_pane(tr::layout::channel_list());
    let width = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| {
            window.find_by_label(&edge).numeric_value()
        })
        .unwrap()
    };
    assert_eq!(width(cx), Some(312.));
    click_label(cx, window, &edge);
    press(cx, window, "right");
    press(cx, window, "right");
    settle(cx, window, |_| true);
    assert_eq!(width(cx), Some(344.));
    save(cx, window, directory, "pane-widened");
    press(cx, window, "home");
    settle(cx, window, |_| true);
    assert_eq!(width(cx), Some(200.));
    save(cx, window, directory, "pane-narrowest");
    press(cx, window, "enter");
    settle(cx, window, |_| true);
    assert_eq!(width(cx), Some(312.));

    // Right to left, the rail is at the right, and the right arrow narrows the list.
    cx.update(|cx| LayoutDirection::Rtl.set_global(cx));
    cx.update_window(window, |_, window, _| window.refresh())
        .unwrap();
    linger(cx, window, Duration::from_millis(300));
    press(cx, window, "right");
    settle(cx, window, |_| true);
    assert_eq!(width(cx), Some(296.));
    save(cx, window, directory, "rtl");
    cx.update(|cx| LayoutDirection::Ltr.set_global(cx));
}

/// Where a channel's options button opens its menu, as the TypeScript client's `ChannelMenu`
/// places it: beside the button, their tops level ("end top"), with the conversation beside the
/// list, and below it at its end ("bottom end") on one pane, where the row spans the window.
fn one_pane_channel_menu(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    let options = tr::mute::options("general");
    let opened = |cx: &mut HeadlessAppContext| -> (Bounds<Pixels>, Bounds<Pixels>) {
        settle(cx, window, |window| {
            window
                .find_all_by_label(&options)
                .iter()
                .any(|element| element.role() == Some(Role::Button))
        });
        cx.update_window(window, |_, window, cx| {
            let button = find_with_role(window, &options, Role::Button);
            click(window, &button, cx);
        })
        .unwrap();
        settle(cx, window, |window| {
            !window.find_all_by_role(Role::Menu).is_empty()
        });
        cx.update_window(window, |_, window, _| {
            let button = find_with_role(window, &options, Role::Button).bounds();
            let menu = window.find_all_by_role(Role::Menu)[0].bounds();
            (button, menu)
        })
        .unwrap()
    };
    let close = |cx: &mut HeadlessAppContext| {
        press(cx, window, "escape");
        settle(cx, window, |window| {
            window.find_all_by_role(Role::Menu).is_empty()
        });
    };
    let (button, menu) = opened(cx);
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "channel-menu-beside");
    assert!(
        menu.left() >= button.right() && menu.left() - button.right() <= px(8.),
        "{menu:?} not beside {button:?}"
    );
    assert!(
        (menu.top() - button.top()).abs() < px(1.),
        "{menu:?} and {button:?} do not begin level"
    );
    close(cx);

    cx.simulate_window_resize(window, size(px(600.), px(720.)));
    click_label(cx, window, &tr::back_to_channels());
    let (button, menu) = opened(cx);
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "one-pane-channel-menu");
    assert!(
        menu.top() >= button.bottom(),
        "{menu:?} not below {button:?}"
    );
    assert!(
        (menu.right() - button.right()).abs() < px(1.),
        "on one pane, {menu:?} does not end where {button:?} does"
    );
    close(cx);
    cx.simulate_window_resize(window, support::drive::WINDOW);
}
