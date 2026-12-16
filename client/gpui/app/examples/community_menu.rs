//! Drives a community's menu on the rail headlessly against a running deployment, as a member who
//! does not own it, checking what each item leaves on the deployment and saving a PNG of each
//! state: `cargo run -p aspen_gpui --example community_menu -- http://127.0.0.1:18700 <directory>`.
//! The menu is opened by a right click, by Shift+F10, and by the Menu key. Registers two accounts,
//! so the deployment must allow registration without an invite. A development build only, since
//! the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::CommunityInclude;
use aspen_client_api::operations;
use aspen_client_api::operations::{
    CreateMessageAnswer, GetCommunityQuery, ListUserCommunitiesQuery,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_client_markup::links::community_url;
use aspen_wire::notification_setting::NotificationLevel;
use aspen_wire::{ChannelId, CommunityId, MessageId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{click, click_label, click_menu_item, linger, save, sign_in};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times out
/// saves the screen as `failed.png` and says what it waited for.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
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
        if started.elapsed() > Duration::from_secs(20) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            panic!("the screen never showed {what}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, label, |window| {
        window.try_find_by_label(label).is_some()
    });
}

/// Waits until a control labelled `label` is drawn, then clicks it.
fn press_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    shows(cx, window, label);
    click_label(cx, window, label);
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
    let started = Instant::now();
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

/// The rail's row for the community named `name`, said as it is or followed by its marks.
fn rail_row(window: &Window, name: &str) -> Option<ElementSnapshot> {
    let marked = format!("{name}, ");
    window
        .find_all_by_role(Role::ListBoxOption)
        .into_iter()
        .find(|row| {
            row.label()
                .is_some_and(|label| label == name || label.starts_with(&marked))
        })
}

/// Right-clicks the rail's row for the community named `name`, opening its menu.
fn right_click_row(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    cx.update_window(window, |_, window, cx| {
        let at = rail_row(window, name)
            .expect("the community's row")
            .bounds()
            .center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
}

fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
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

/// The communities `client`'s account is a member of, by id and name.
fn memberships(client: &Client) -> Vec<(CommunityId, String)> {
    block_on(client.call(operations::list_user_communities(
        &"@me".to_owned(),
        &ListUserCommunitiesQuery { include: None },
    )))
    .expect("reading the member's communities")
    .data
    .into_iter()
    .map(|community| (community.id, community.name))
    .collect()
}

/// The level `client`'s account has set for the whole of `community`, if any.
fn community_level(client: &Client, community: CommunityId) -> Option<NotificationLevel> {
    let query = GetCommunityQuery {
        include: Some(vec![CommunityInclude::Notifications]),
    };
    block_on(client.call(operations::get_community(&community, &query)))
        .expect("reading the community")
        .included
        .notification_settings
        .into_iter()
        .flatten()
        .find(|setting| setting.channel.is_none() && setting.category.is_none())
        .map(|setting| setting.level)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let owner_name = support::register(&io, &origin);
    let member_name = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &owner_name, &member_name);
    let owner = support::signed_in(&io, &origin, &owner_name);
    let member = support::signed_in(&io, &origin, &member_name);
    let [(community, name)] = memberships(&member)
        .try_into()
        .expect("the member is in the seeded community alone");
    let random = block_on(owner.call(operations::list_community_channels(&community)))
        .expect("listing its channels")
        .data
        .into_iter()
        .find(|channel| channel.name == "random")
        .expect("the seeded community's second channel")
        .id;

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &member_name);
    settle(&mut cx, window, "the community's row", |window| {
        rail_row(window, &name).is_some()
    });
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    // A message the member has not read, in the channel they are not shown, so the community is
    // unread until its menu marks it read.
    let unread = post(&owner, random, "Anyone for the release check?");
    let unread_label = tr::unread_label(&name);
    shows(&mut cx, window, &unread_label);

    // A right click on the row opens its menu, which offers Mark read while the community is
    // unread, and marks every channel of it read.
    right_click_row(&mut cx, window, &name);
    shows(&mut cx, window, &tr::context_menu::mark_read());
    save(&mut cx, window, &directory, "community-menu");
    click_label(&mut cx, window, &tr::context_menu::mark_read());
    until_held(
        &mut cx,
        window,
        "both channels read to their newest message",
        || {
            [(seeded.channel, seeded.newest), (random, unread)].map(|(channel, newest)| {
                block_on(member.call(operations::get_read_state(&channel)))
                    .expect("reading a read position")
                    .last_read
                    == newest
            })
        },
        |read| read.iter().all(|read| *read),
    );
    shows(&mut cx, window, &name);
    save(&mut cx, window, &directory, "community-marked-read");

    // Focused, the row opens its menu on Shift+F10, without Mark read now nothing is unread; Copy
    // link copies the community's link.
    cx.update_window(window, |_, window, cx| {
        let row = rail_row(window, &name).expect("the community's row");
        click(window, &row, cx);
    })
    .unwrap();
    linger(&mut cx, window, Duration::from_millis(300));
    press(&mut cx, window, "shift-f10");
    shows(&mut cx, window, &tr::reports::copy_link());
    cx.update_window(window, |_, window, _| {
        assert!(
            window
                .try_find_by_label(&tr::context_menu::mark_read())
                .is_none(),
            "Mark read is offered while nothing is unread"
        );
        assert!(
            window
                .try_find_by_label(&tr::community_settings::leave())
                .is_some(),
            "a member who does not own the community is offered Leave"
        );
    })
    .unwrap();
    save(&mut cx, window, &directory, "community-menu-keyboard");
    click_label(&mut cx, window, &tr::reports::copy_link());
    let link = community_url(&origin, &community.0.to_string()).expect("the community's link");
    let started = Instant::now();
    loop {
        let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        if copied.as_deref() == Some(link.as_str()) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the clipboard holds {copied:?}, not {link}"
        );
        linger(&mut cx, window, Duration::from_millis(50));
    }
    // The toast is drawn as text, not a control, so it is seen in the screen saved.
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "community-link-copied");

    // The Menu key opens it too; its Notifications submenu sets the community's level.
    press(&mut cx, window, "menu");
    click_menu_item(&mut cx, window, &tr::notifications::menu());
    press_label(&mut cx, window, &tr::notifications::levels::tags());
    until_held(
        &mut cx,
        window,
        "the community set to notify of tags",
        || community_level(&member, community),
        |level| *level == Some(NotificationLevel::Tags),
    );

    // Leave asks first, then leaves, and the home goes on without the community.
    press(&mut cx, window, "shift-f10");
    press_label(&mut cx, window, &tr::community_settings::leave());
    shows(&mut cx, window, &tr::context_menu::leave_heading(&name));
    save(&mut cx, window, &directory, "community-leave-confirm");
    click_label(&mut cx, window, &tr::community_settings::leave());
    until_held(
        &mut cx,
        window,
        "the member gone from the community",
        || memberships(&member),
        Vec::is_empty,
    );
    settle(
        &mut cx,
        window,
        "the rail without the community",
        |window| rail_row(window, &name).is_none(),
    );
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "community-left");

    // Its owner is not offered Leave.
    let window = sign_in(&mut cx, &io, &origin, &owner_name);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(&mut cx, window, "the owner's row for it", |window| {
        rail_row(window, &name).is_some()
    });
    right_click_row(&mut cx, window, &name);
    shows(&mut cx, window, &tr::reports::copy_link());
    cx.update_window(window, |_, window, _| {
        assert!(
            window
                .try_find_by_label(&tr::community_settings::leave())
                .is_none(),
            "the owner is offered Leave"
        );
    })
    .unwrap();
    save(&mut cx, window, &directory, "community-menu-owner");
}
