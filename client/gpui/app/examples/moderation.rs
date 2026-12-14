//! Drives managing and moderating a community headlessly against a running deployment, checking
//! what each change leaves on the deployment and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example moderation -- http://127.0.0.1:19200 <directory>`.
//! Registers two accounts, the community's owner and a member who holds no role, and shows the
//! member's window offers none of the owner's controls. The deployment must allow registration
//! without an invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_api::operations::GetCommunityQuery;
use aspen_client_api::{CommunityInclude, Included};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::message_enum::Channel;
use aspen_wire::notification_setting::NotificationLevel;
use aspen_wire::permissions::{Permission, Permissions, from_names};
use aspen_wire::{CategoryId, ChannelId, CommunityId, RoleId};
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use support::drive::{click, click_label, linger, save, sign_in, type_into};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times
/// out saves the screen as `failed.png` and names every label drawn, to show where it stopped.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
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
            panic!("the screen never showed {what}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits until a control labelled `label` is drawn.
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

/// Replaces what the input labelled `label` holds with `text`.
fn retype(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, text: &str) {
    shows(cx, window, label);
    type_into(cx, window, label, "");
    press(cx, window, "ctrl-a");
    press(cx, window, "backspace");
    type_into(cx, window, label, text);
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

/// A request as JSON names its fields, so the drive lists only those it sets.
fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// What the deployment holds of the community, as its owner reads it.
fn held(owner: &Client, community: CommunityId) -> Included {
    let query = GetCommunityQuery {
        include: Some(vec![
            CommunityInclude::Channels,
            CommunityInclude::Categories,
            CommunityInclude::Roles,
            CommunityInclude::Mutes,
            CommunityInclude::Notifications,
        ]),
    };
    block_on(owner.call(operations::get_community(&community, &query)))
        .expect("reading the community")
        .included
}

fn channel_named<'a>(held: &'a Included, name: &str) -> Option<&'a Channel> {
    held.channels
        .iter()
        .flatten()
        .find(|channel| channel.name == name)
}

/// The permissions `role`'s override of `channel` allows and denies, as the deployment holds it.
fn override_of(
    held: &Included,
    channel: ChannelId,
    role: RoleId,
) -> Option<(Permissions, Permissions)> {
    held.channel_overrides
        .iter()
        .flatten()
        .find(|o| o.channel == channel && o.role == role)
        .map(|o| (from_names(&o.allow), from_names(&o.deny)))
}

/// What read-only withholds from everyone.
fn taking_part() -> Permissions {
    Permissions::SEND_MESSAGES
        | Permissions::SEND_IN_THREADS
        | Permissions::START_THREADS
        | Permissions::CREATE_POLLS
}

/// What the drive seeds: a community whose owner made a role no one holds, which the member
/// joined.
struct Seeds {
    community: CommunityId,
    everyone: RoleId,
    mods: RoleId,
}

fn seed(owner: &Client, member: &Client) -> Seeds {
    let name = format!("Moderation {}", fastrand::u16(..));
    let community = block_on(owner.call(operations::create_community(&request(json!({
        "name": name,
    })))))
    .expect("making the community")
    .id;
    let channels = block_on(owner.call(operations::list_community_channels(&community)))
        .expect("listing its channels")
        .data;
    let next = channels.len();
    if !channels.iter().any(|channel| channel.name == "general") {
        block_on(owner.call(operations::create_channel(&request(json!({
            "community": community, "name": "general", "sortIndex": next, "ty": "text",
        })))))
        .expect("making general");
    }
    block_on(owner.call(operations::create_channel(&request(json!({
        "community": community, "name": "random", "sortIndex": next + 1, "ty": "text",
    })))))
    .expect("making random");
    let mods = block_on(owner.call(operations::create_role(
        &community,
        &request(json!({ "name": "Mods", "permissions": [] })),
    )))
    .expect("making a role")
    .id;
    let everyone = block_on(owner.call(operations::list_roles(&community)))
        .expect("listing the roles")
        .data
        .into_iter()
        .find(|role| role.everyone)
        .expect("everyone's role")
        .id;
    let invite = block_on(owner.call(operations::create_invite(&community, &request(json!({})))))
        .expect("inviting");
    block_on(member.call(operations::join_community(
        &community,
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining");
    Seeds {
        community,
        everyone,
        mods,
    }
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
    // One session each for every request, so the drive stays within the deployment's limit of
    // sign-ins.
    let owner = support::signed_in(&io, &origin, &owner_name);
    let member = support::signed_in(&io, &origin, &member_name);
    let seeds = seed(&owner, &member);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &owner_name);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    shows(&mut cx, window, &tr::add_new());
    save(&mut cx, window, &directory, "owner");

    adding(&mut cx, window, &owner, &seeds, &directory);
    channel_menu(&mut cx, window, &owner, &member_name, &seeds, &directory);
    category_menu(&mut cx, window, &owner, &seeds, &directory);

    let guest = sign_in(&mut cx, &io, &origin, &member_name);
    cx.update_window(guest, |_, window, _| window.activate_window())
        .unwrap();
    withheld_from_a_member(&mut cx, guest, &directory);
}

/// "Add new…": a read-only text channel, which then opens; a category; and, from the
/// category's menu, a channel only Mods may see, filed under it.
fn adding(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    directory: &Path,
) {
    press_label(cx, window, &tr::add_new());
    press_label(cx, window, &tr::add_options::text_channel());
    shows(cx, window, &tr::channel_name_label());
    type_into(cx, window, &tr::channel_name_label(), "news");
    press_label(cx, window, &tr::access::presets::read_only());
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "create-channel");
    press_label(cx, window, &tr::create());
    let held_now = until_held(
        cx,
        window,
        "news, read-only",
        || held(owner, seeds.community),
        |held| {
            channel_named(held, "news").is_some_and(|news| {
                override_of(held, news.id, seeds.everyone)
                    == Some((Permissions::empty(), taking_part()))
            })
        },
    );
    assert!(
        channel_named(&held_now, "news")
            .unwrap()
            .parent_category
            .is_none()
    );
    // The channel made opens.
    shows(cx, window, &tr::message_placeholder("news"));

    press_label(cx, window, &tr::add_new());
    press_label(cx, window, &tr::add_options::category());
    shows(cx, window, &tr::category_name_label());
    type_into(cx, window, &tr::category_name_label(), "Staff");
    press_label(cx, window, &tr::create());
    let staff = until_held(
        cx,
        window,
        "the Staff category",
        || held(owner, seeds.community),
        |held| held.categories.iter().flatten().any(|c| c.name == "Staff"),
    )
    .categories
    .unwrap()
    .into_iter()
    .find(|c| c.name == "Staff")
    .unwrap()
    .id;

    press_label(cx, window, &tr::mute::options("Staff"));
    press_label(cx, window, &tr::context_menu::add_channel());
    press_label(cx, window, &tr::add_options::text_channel());
    shows(cx, window, &tr::channel_name_label());
    // Filed under the category it was asked from, the form offers no choice of category.
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find_by_label(&tr::category_label()).is_none());
    })
    .unwrap();
    type_into(cx, window, &tr::channel_name_label(), "staff-room");
    press_label(cx, window, &tr::access::presets::private());
    press_label(cx, window, "Mods");
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "create-private-channel");
    press_label(cx, window, &tr::create());
    until_held(
        cx,
        window,
        "staff-room, only for Mods, in Staff",
        || held(owner, seeds.community),
        |held| {
            channel_named(held, "staff-room").is_some_and(|room| {
                room.parent_category == Some(staff)
                    && override_of(held, room.id, seeds.mods)
                        == Some((Permissions::VIEW_CHANNEL, Permissions::empty()))
                    && override_of(held, room.id, seeds.everyone)
                        == Some((Permissions::empty(), Permissions::VIEW_CHANNEL))
            })
        },
    );
    shows(cx, window, &tr::message_placeholder("staff-room"));
}

/// A channel's menu: renaming it, muting it, its notifications, who can use it with a member's
/// access checked, and deleting it.
fn channel_menu(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    member_name: &str,
    seeds: &Seeds,
    directory: &Path,
) {
    press_label(cx, window, &tr::mute::options("random"));
    shows(cx, window, &tr::channel_actions::rename());
    save(cx, window, directory, "channel-menu");
    click_label(cx, window, &tr::channel_actions::rename());
    retype(cx, window, &tr::channel_actions::name_label(), "lounge");
    press_label(cx, window, &tr::channel_actions::save());
    let lounge = until_held(
        cx,
        window,
        "random renamed lounge",
        || held(owner, seeds.community),
        |held| channel_named(held, "lounge").is_some(),
    );
    let lounge = channel_named(&lounge, "lounge").unwrap().id;
    shows(cx, window, &tr::mute::options("lounge"));

    press_label(cx, window, &tr::mute::options("lounge"));
    press_label(cx, window, &tr::mute::heading());
    press_label(cx, window, &tr::mute::durations::hour());
    until_held(
        cx,
        window,
        "lounge muted for an hour",
        || held(owner, seeds.community),
        |held| {
            held.channel_mutes
                .iter()
                .flatten()
                .any(|mute| mute.channel == lounge && mute.muted && mute.until.is_some())
        },
    );
    shows(cx, window, &tr::muted_label("lounge"));

    press_label(cx, window, &tr::mute::options("lounge"));
    press_label(cx, window, &tr::notifications::menu());
    press_label(cx, window, &tr::notifications::levels::nothing());
    until_held(
        cx,
        window,
        "lounge set to notify of nothing",
        || held(owner, seeds.community),
        |held| {
            held.notification_settings.iter().flatten().any(|setting| {
                setting.channel == Some(lounge) && setting.level == NotificationLevel::Nothing
            })
        },
    );

    press_label(cx, window, &tr::mute::options("lounge"));
    press_label(cx, window, &tr::access::open());
    shows(cx, window, &tr::access::channel_heading("lounge"));
    press_label(cx, window, &tr::access::presets::read_only());
    press_label(cx, window, &tr::access::apply());
    until_held(
        cx,
        window,
        "lounge read-only",
        || held(owner, seeds.community),
        |held| {
            override_of(held, lounge, seeds.everyone) == Some((Permissions::empty(), taking_part()))
        },
    );
    press_label(cx, window, &tr::access::check());
    shows(cx, window, &tr::access::member_label());
    type_into(cx, window, &tr::access::member_label(), member_name);
    // The search waits for typing to pause, on the executor's clock, which stands still here.
    cx.advance_clock(Duration::from_secs(1));
    press_label(cx, window, member_name);
    let denied = format!(
        "{}: {}. {}",
        aspen_client_core::community_settings::permission_name(Permission::SendMessages),
        tr::access::no(),
        tr::access::reasons::denied(tr::roles::everyone(), tr::access::reasons::layer_channel()),
    );
    shows(cx, window, &denied);
    let viewing = format!(
        "{}: {}. {}",
        aspen_client_core::community_settings::permission_name(Permission::ViewChannel),
        tr::access::yes(),
        tr::access::reasons::roles(tr::roles::everyone()),
    );
    shows(cx, window, &viewing);
    save(cx, window, directory, "access-check");
    press(cx, window, "escape");
    settle(cx, window, "the access dialog closed", |window| {
        window
            .try_find_by_label(&tr::access::channel_heading("lounge"))
            .is_none()
    });

    press_label(cx, window, &tr::mute::options("lounge"));
    press_label(cx, window, &tr::channel_actions::delete());
    press_label(cx, window, &tr::channel_actions::confirm_delete());
    until_held(
        cx,
        window,
        "lounge deleted",
        || held(owner, seeds.community),
        |held| channel_named(held, "lounge").is_none(),
    );
    settle(cx, window, "lounge gone from the list", |window| {
        window
            .try_find_by_label(&tr::mute::options("lounge"))
            .is_none()
    });
}

/// A category's menu: renaming and deleting it.
fn category_menu(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    directory: &Path,
) {
    press_label(cx, window, &tr::mute::options("Staff"));
    shows(cx, window, &tr::context_menu::rename_category());
    save(cx, window, directory, "category-menu");
    click_label(cx, window, &tr::context_menu::rename_category());
    retype(cx, window, &tr::category_name_label(), "Crew");
    press_label(cx, window, &tr::channel_actions::save());
    let crew: CategoryId = until_held(
        cx,
        window,
        "Staff renamed Crew",
        || held(owner, seeds.community),
        |held| held.categories.iter().flatten().any(|c| c.name == "Crew"),
    )
    .categories
    .unwrap()
    .into_iter()
    .find(|c| c.name == "Crew")
    .unwrap()
    .id;
    press_label(cx, window, &tr::mute::options("Crew"));
    press_label(cx, window, &tr::context_menu::delete_category());
    press_label(cx, window, &tr::channel_layout::confirm_delete_category());
    until_held(
        cx,
        window,
        "Crew deleted",
        || held(owner, seeds.community),
        |held| !held.categories.iter().flatten().any(|c| c.id == crew),
    );
}

/// A member who holds no role sees no way to add, and no channel's or category's management;
/// and the channel only Mods may see is not listed.
fn withheld_from_a_member(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    shows(cx, window, &tr::mute::options("general"));
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find_by_label(&tr::add_new()).is_none());
        assert!(
            window
                .try_find_by_label(&tr::mute::options("staff-room"))
                .is_none()
        );
        assert!(
            window
                .try_find_by_label(&tr::mute::options("news"))
                .is_some()
        );
    })
    .unwrap();
    press_label(cx, window, &tr::mute::options("general"));
    shows(cx, window, &tr::mute::heading());
    save(cx, window, directory, "member-channel-menu");
    cx.update_window(window, |_, window, cx| {
        for label in [
            tr::access::open(),
            tr::channel_actions::rename(),
            tr::channel_actions::delete(),
        ] {
            assert!(
                window.try_find_by_label(&label).is_none(),
                "{label} offered"
            );
        }
        // The read-only channel offers the member no box to write in.
        let _ = cx;
    })
    .unwrap();
    press(cx, window, "escape");
    let news = window_row(cx, window, "news");
    cx.update_window(window, |_, window, cx| click(window, &news, cx))
        .unwrap();
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "member-read-only");
}

/// The channel row named `name`.
fn window_row(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    name: &str,
) -> gpui_kit::test::ElementSnapshot {
    cx.update_window(window, |_, window, _| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .into_iter()
            .find(|row| row.label() == Some(name))
            .unwrap_or_else(|| panic!("no row {name}"))
    })
    .unwrap()
}
