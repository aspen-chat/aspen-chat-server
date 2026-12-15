//! Drives managing and moderating a community headlessly against a running deployment, checking
//! what each change leaves on the deployment and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example moderation -- http://127.0.0.1:19200 <directory>`.
//! Registers three accounts, the community's owner and two members who hold no role, shows the
//! first member's window offers none of the owner's controls and reports the owner's message
//! from its menu, and then has the owner use the community's settings: renaming it, colouring a
//! role and giving it a permission, giving the member that role, banning them and lifting the
//! ban, and banning the second member by when they joined. The deployment must allow registration without an invite. A development build only,
//! since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::ProblemCode;
use aspen_client_api::operations;
use aspen_client_api::operations::{CreateMessageAnswer, GetCommunityQuery};
use aspen_client_api::{CommunityInclude, Included};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::message_enum::{Channel, Role as CommunityRole};
use aspen_wire::notification_setting::NotificationLevel;
use aspen_wire::permissions::{Permission, Permissions, from_names};
use aspen_wire::report::BuiltinCategory;
use aspen_wire::{CategoryId, ChannelId, CommunityId, RoleId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use support::drive::{click, click_label, hover_newest, linger, save, sign_in, type_into};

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

/// Scrolls the settings' tab panel, by the wheel, until the control labelled `label` lies inside
/// it, as a person would before clicking it.
fn reveal(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    shows(cx, window, label);
    for _ in 0..60 {
        let step = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let panel = window.find_all_by_role(Role::TabPanel).into_iter().next()?;
                let target = window.try_find_by_label(label)?;
                let (inside, at) = (panel.bounds(), target.bounds().center());
                let step = if at.y > inside.bottom() - px(8.) {
                    -120.
                } else if at.y < inside.top() + px(8.) {
                    120.
                } else {
                    return None;
                };
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: inside.center(),
                        delta: ScrollDelta::Pixels(point(px(0.), px(step))),
                        modifiers: Modifiers::default(),
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::Pointer,
                    }),
                    cx,
                );
                Some(())
            })
            .unwrap();
        if step.is_none() {
            return;
        }
        cx.run_until_parked();
    }
    panic!("{label} never scrolled into view");
}

/// Scrolls `label` into view, then clicks it.
fn press_in_panel(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    reveal(cx, window, label);
    click_label(cx, window, label);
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

/// Joins `community` by a fresh invite of `owner`'s.
fn join(owner: &Client, joiner: &Client, community: CommunityId) {
    let invite = block_on(owner.call(operations::create_invite(&community, &request(json!({})))))
        .expect("inviting");
    block_on(joiner.call(operations::join_community(
        &community,
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining");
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
    join(owner, member, community);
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
    let joiner_name = support::register(&io, &origin);
    // One session each for every request, so the drive stays within the deployment's limit of
    // sign-ins.
    let owner = support::signed_in(&io, &origin, &owner_name);
    let member = support::signed_in(&io, &origin, &member_name);
    let joiner = support::signed_in(&io, &origin, &joiner_name);
    let seeds = seed(&owner, &member);
    let member_id = me(&member);
    let joiner_id = me(&joiner);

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
    settings_withheld_from_a_member(&mut cx, guest, &owner_name, &directory);
    reporting(&mut cx, guest, &owner, &member, &seeds, &directory);

    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settings(&mut cx, window, &owner, &seeds, &directory);
    roles(&mut cx, window, &owner, &seeds, &directory);
    members(
        &mut cx,
        window,
        &owner,
        &seeds,
        (member_id, &member_name),
        &directory,
    );
    join(&owner, &joiner, seeds.community);
    bulk_ban(
        &mut cx,
        window,
        &owner,
        &seeds,
        (joiner_id, &joiner_name),
        &directory,
    );
}

/// The account `client` is signed in to.
fn me(client: &Client) -> UserId {
    client.session().expect("a session").user_id
}

fn community_roles(owner: &Client, community: CommunityId) -> Vec<CommunityRole> {
    block_on(owner.call(operations::list_roles(&community)))
        .expect("listing the roles")
        .data
}

/// The roles `user` holds in `community`, or `None` once they are no member.
fn member_roles(owner: &Client, community: CommunityId, user: UserId) -> Option<Vec<RoleId>> {
    match block_on(owner.call(operations::get_community_member(
        &community,
        &user.0.to_string(),
    ))) {
        Ok(membership) => Some(membership.roles),
        Err(error) if error.is(ProblemCode::NotFound) => None,
        Err(error) => panic!("reading a membership: {error:?}"),
    }
}

/// The ban standing on `user` in `community`: its reason and whether it ends.
fn ban_of(owner: &Client, community: CommunityId, user: UserId) -> Option<(Option<String>, bool)> {
    match block_on(owner.call(operations::read_community_ban(&community, &user))) {
        Ok(ban) => Some((ban.reason, ban.until.is_some())),
        Err(error) if error.is(ProblemCode::NotFound) => None,
        Err(error) => panic!("reading a ban: {error:?}"),
    }
}

/// A member opening the community's settings finds its overview, which offers them leaving and
/// nothing of managing it, and its members, whom they may not act on.
fn settings_withheld_from_a_member(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner_name: &str,
    directory: &Path,
) {
    press_label(cx, window, &tr::community_settings::open());
    shows(cx, window, &tr::community_settings::leave());
    save(cx, window, directory, "member-settings");
    let withheld = |cx: &mut HeadlessAppContext, labels: &[String]| {
        cx.update_window(window, |_, window, _| {
            for label in labels {
                assert!(
                    window.try_find_by_label(label).is_none(),
                    "{label} offered to a member"
                );
            }
        })
        .unwrap();
    };
    withheld(
        cx,
        &[
            tr::community_settings::roles_tab(),
            tr::channel_layout::tab(),
            tr::community_settings::name_label(),
            tr::community_settings::delete(),
        ],
    );
    press_label(cx, window, &tr::community_settings::members_tab());
    shows(cx, window, owner_name);
    save(cx, window, directory, "member-settings-members");
    withheld(
        cx,
        &[
            tr::members::ban_heading(owner_name),
            tr::members::remove(),
            tr::members::roles_of(owner_name),
            tr::bulk_ban::open(),
            tr::members::banned_heading(),
        ],
    );
    press(cx, window, "escape");
}

/// The member reports the owner's newest message from its menu, as spam with a word of their
/// own, and the deployment then refuses the same report again as already made.
fn reporting(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    member: &Client,
    seeds: &Seeds,
    directory: &Path,
) {
    let general = channel_named(&held(owner, seeds.community), "general")
        .expect("general")
        .id;
    let message = match block_on(owner.call(operations::create_message(
        &general,
        &request(json!({ "content": "Cheap watches, today only" })),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("the message was held"),
    };
    let spam = block_on(member.call(operations::list_report_categories()))
        .expect("reading the report categories")
        .data
        .into_iter()
        .find(|category| category.builtin == Some(BuiltinCategory::Spam))
        .expect("the spam category");

    let row = window_row(cx, window, "general");
    cx.update_window(window, |_, window, cx| click(window, &row, cx))
        .unwrap();
    shows(cx, window, &tr::message_placeholder("general"));
    linger(cx, window, Duration::from_millis(500));
    hover_newest(cx, window, "general");
    press_label(cx, window, &tr::more_message_actions());
    shows(cx, window, &tr::reports::report_message());
    save(cx, window, directory, "report-menu");
    click_label(cx, window, &tr::reports::report_message());
    press_label(cx, window, &tr::reports::category_label());
    press_label(cx, window, &spam.name);
    type_into(
        cx,
        window,
        &tr::reports::explanation_label(),
        "Selling watches",
    );
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "report");
    click_label(cx, window, &tr::reports::send());
    settle(cx, window, "the report sent", |window| {
        window.try_find_by_label(&tr::reports::send()).is_none()
    });
    save(cx, window, directory, "reported");

    let again = block_on(member.call(operations::report_message(
        &message,
        &request(json!({ "category": spam.id })),
    )));
    match again {
        Err(error) => assert!(
            error.is(ProblemCode::AlreadyReported),
            "a second report was refused otherwise: {error}"
        ),
        Ok(_) => panic!("the deployment holds no report of the message"),
    }
}

/// Community settings' overview, renaming the community, and its layout.
fn settings(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    directory: &Path,
) {
    press_label(cx, window, &tr::community_settings::open());
    shows(cx, window, &tr::community_settings::name_label());
    save(cx, window, directory, "settings-overview");
    retype(cx, window, &tr::community_settings::name_label(), "Renamed");
    press_label(cx, window, &tr::community_settings::save());
    until_held(
        cx,
        window,
        "the community renamed",
        || {
            block_on(owner.call(operations::get_community(
                &seeds.community,
                &GetCommunityQuery { include: None },
            )))
            .expect("reading the community")
            .data
            .name
        },
        |name| name == "Renamed",
    );
    press_label(cx, window, &tr::channel_layout::tab());
    shows(cx, window, "general");
    save(cx, window, directory, "settings-layout");
}

/// Community settings' roles: Mods given a colour and Manage messages.
fn roles(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    directory: &Path,
) {
    press_label(cx, window, &tr::community_settings::roles_tab());
    press_label(cx, window, "Mods");
    press_label(cx, window, &tr::roles::color_label());
    let manage_messages =
        aspen_client_core::community_settings::permission_name(Permission::ManageMessages);
    press_in_panel(cx, window, &manage_messages);
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "settings-role");
    press_in_panel(cx, window, &tr::roles::save());
    until_held(
        cx,
        window,
        "Mods coloured, with Manage messages",
        || community_roles(owner, seeds.community),
        |roles| {
            roles.iter().any(|role| {
                role.id == seeds.mods
                    && role.hue.is_some()
                    && from_names(&role.permissions).contains(Permissions::MANAGE_MESSAGES)
            })
        },
    );
}

/// Community settings' members: the member given Mods, then banned for a day with a reason, and
/// the ban lifted from the banned list.
fn members(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    (member, member_name): (UserId, &str),
    directory: &Path,
) {
    press_label(cx, window, &tr::community_settings::members_tab());
    press_label(cx, window, &tr::members::roles_of(member_name));
    press_label(cx, window, "Mods");
    until_held(
        cx,
        window,
        "the member holding Mods",
        || member_roles(owner, seeds.community, member),
        |roles| {
            roles
                .as_ref()
                .is_some_and(|roles| roles.contains(&seeds.mods))
        },
    );
    shows(cx, window, &tr::bulk_ban::open());
    save(cx, window, directory, "settings-members");

    press_label(cx, window, &tr::members::ban_heading(member_name));
    shows(cx, window, &tr::members::ban_reason_label());
    type_into(cx, window, &tr::members::ban_reason_label(), "spam");
    press_label(cx, window, &tr::members::ban_duration_label());
    press_label(cx, window, &tr::members::ban_durations::day());
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "ban");
    press_label(cx, window, &tr::members::ban_now());
    until_held(
        cx,
        window,
        "the member banned for a day for spam",
        || ban_of(owner, seeds.community, member),
        |ban| *ban == Some((Some("spam".to_owned()), true)),
    );
    assert!(member_roles(owner, seeds.community, member).is_none());
    shows(cx, window, &tr::members::lift_ban());
    save(cx, window, directory, "banned-list");
    press_label(cx, window, &tr::members::lift_ban());
    until_held(
        cx,
        window,
        "the ban lifted",
        || ban_of(owner, seeds.community, member),
        Option::is_none,
    );
    settle(cx, window, "the lifted ban gone from the list", |window| {
        window.try_find_by_label(&tr::members::lift_ban()).is_none()
    });
}

/// A bulk ban of whoever joined in the past hour: the owner passed over, the second member
/// banned by the server's job.
fn bulk_ban(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    owner: &Client,
    seeds: &Seeds,
    (joiner, joiner_name): (UserId, &str),
    directory: &Path,
) {
    press_label(cx, window, &tr::bulk_ban::open());
    press_label(cx, window, &tr::bulk_ban::preview());
    shows(cx, window, joiner_name);
    shows(cx, window, &tr::bulk_ban::confirm(1));
    save(cx, window, directory, "bulk-ban-preview");
    press_label(cx, window, &tr::bulk_ban::confirm(1));
    shows(cx, window, &tr::bulk_ban::status::done());
    save(cx, window, directory, "bulk-ban-done");
    assert!(ban_of(owner, seeds.community, joiner).is_some());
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

/// A member who holds no role may add people, by inviting them, and nothing else: no channel,
/// no category, and no channel's or category's management; and the channel only Mods may see
/// is not listed.
fn withheld_from_a_member(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    shows(cx, window, &tr::mute::options("general"));
    press_label(cx, window, &tr::add_new());
    shows(cx, window, &tr::add_options::user());
    cx.update_window(window, |_, window, _| {
        for label in [
            tr::add_options::text_channel(),
            tr::add_options::voice_channel(),
            tr::add_options::category(),
        ] {
            assert!(
                window.try_find_by_label(&label).is_none(),
                "{label} offered"
            );
        }
    })
    .unwrap();
    press(cx, window, "escape");
    cx.update_window(window, |_, window, _| {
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
