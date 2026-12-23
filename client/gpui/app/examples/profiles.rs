//! Drives people's cards, the caller's own profile, their settings, and their presence
//! headlessly against a running deployment, checking what each change leaves on the deployment
//! and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example profiles -- http://127.0.0.1:19380 <directory>`.
//! Registers the caller, a pal who shares a community with them and takes a nickname there, and
//! a third who makes a community, lets the caller join, and deletes their account, so the
//! system account tells the caller they own it now. Opens a card from a message, a reaction's
//! reactors, the community's members, and a DM's header, and the system account's from its
//! notice; checks the card's picture spans it beside the dots that open the pal's menu; blocks and
//! unblocks, clears the nickname, and messages the pal from the card; in the community's
//! Overview, chooses how much of it the caller is told of and takes and clears a nickname; edits
//! the profile and gives it a picture dropped on its field; chooses an away status for an hour;
//! and changes each setting, among them the language to each pseudo-locale and the contrast to
//! more. The deployment must allow registration without an invite. A development build only,
//! since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::CommunityInclude;
use aspen_client_api::operations::{self, ListBlocksQuery, ListDmsQuery, ListUserCommunitiesQuery};
use aspen_client_core::i18n::{ACCENTED, MIRRORED, tr};
use aspen_client_core::net::Client;
use aspen_client_core::preferences::{
    EMOTICON_EMOJI, LANGUAGE, MESSAGE_SPACING, MESSAGE_TEXT_SIZE, MOTION_SPEED, TYPING_NOTICES,
};
use aspen_client_core::presence::{DURATIONS, duration_name, status_name};
use aspen_client_io::Io;
use aspen_gpui::settings::Section;
use aspen_gpui::theme::{ActiveTokens as _, ContrastChoice, Look, Palette, SchemeChoice};
use aspen_wire::message_enum::User;
use aspen_wire::notification_setting::NotificationLevel;
use aspen_wire::user::{PresenceOverride, UserOnlineStatus};
use aspen_wire::{CommunityId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use support::drive::{
    BoxOf, choose_in_settings, choose_language, click, click_community_tab, community_tab,
    is_message_box, linger, open_dms, reveal_in, reveal_in_settings, save, show_section, shows_box,
    sign_in, status_choice, type_into, within,
};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// The pal's nickname in the seeded community.
const NICKNAME: &str = "Pally";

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
            let labels = cx
                .update_window(window, |_, window, _| {
                    window
                        .elements()
                        .iter()
                        .filter_map(|element| element.label().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap();
            panic!("the screen never showed {what}; it showed {labels:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Waits until something labelled `label` is drawn.
fn wait_for(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, label, |window| shows(window, label));
}

/// Waits until the card shown is `name`'s, its heading naming them.
fn card_of(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    settle(cx, window, &format!("{name}'s card"), |window| {
        window
            .find_all_by_label(name)
            .iter()
            .any(|element| within(element, "card-name"))
    });
}

/// Whether a card is open.
fn card_open(window: &Window) -> bool {
    window
        .elements()
        .iter()
        .any(|element| within(element, "card-name"))
}

/// Clicks the one element labelled `label` that `keep` keeps, where others share the label.
fn click_where(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    keep: impl Fn(&ElementSnapshot) -> bool,
) {
    settle(cx, window, label, |window| {
        window.find_all_by_label(label).iter().any(&keep)
    });
    // A card taller than the window scrolls within its dialog, and a menu over one, which may
    // reach past it, does not.
    let scrolls = cx
        .update_window(window, |_, window, _| {
            !window.find_all_by_role(Role::Dialog).is_empty()
                && window.find_all_by_role(Role::Menu).is_empty()
        })
        .unwrap();
    if scrolls {
        support::drive::reveal_where(
            cx,
            window,
            label,
            |window| window.find_all_by_label(label).into_iter().find(&keep),
            support::drive::dialog_surface,
        );
    }
    cx.update_window(window, |_, window, cx| {
        let mut found: Vec<_> = window
            .find_all_by_label(label)
            .into_iter()
            .filter(|element| keep(element))
            .collect();
        assert_eq!(found.len(), 1, "{} elements labelled {label}", found.len());
        click(window, &found.pop().unwrap(), cx);
    })
    .unwrap();
}

/// Waits for the one element labelled `label`, then clicks it.
fn press_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    click_where(cx, window, label, |_| true);
}

fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
}

/// Moves the slider labelled `label` in Settings to its `steps`th step by its keys, as someone at
/// a keyboard would: clicking it focuses it, Home takes it to its start, and each Right a step on,
/// to where its value is `lands_at`.
fn slide_in_settings(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    steps: usize,
    lands_at: f64,
) {
    press_in_settings(cx, window, Section::Appearance, label);
    let focused = cx
        .update_window(window, |_, window, _| window.find_by_label(label).focused())
        .unwrap();
    assert_eq!(
        focused,
        Some(true),
        "clicking the {label} slider focuses it"
    );
    press(cx, window, "home");
    for _ in 0..steps {
        press(cx, window, "right");
    }
    let at = cx
        .update_window(window, |_, window, _| {
            window.find_by_label(label).numeric_value()
        })
        .unwrap();
    assert_eq!(
        at,
        Some(lands_at),
        "each key stepped on from the last, not from the value kept before it"
    );
}

/// Replaces what the input labelled `label` holds with `text`.
fn retype(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, text: &str) {
    wait_for(cx, window, label);
    type_into(cx, window, label, "");
    press(cx, window, "secondary-a");
    press(cx, window, "backspace");
    type_into(cx, window, label, text);
}

/// Shows `section` of Settings and scrolls `label` into view in it, then clicks it.
fn press_in_settings(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    section: Section,
    label: &str,
) {
    reveal_in_settings(cx, window, section, label);
    press_label(cx, window, label);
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

/// A request as JSON names its fields.
fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

struct Person {
    name: String,
    id: UserId,
    client: Client,
}

impl Person {
    fn new(io: &Io, origin: &str, name: String) -> Person {
        let client = support::signed_in(io, origin, &name);
        let id = client.session().expect("signed in").user_id;
        Person { name, id, client }
    }

    fn record(&self) -> User {
        block_on(self.client.call(operations::get_user(&"@me".to_owned())))
            .expect("reading the account")
    }

    fn blocks(&self) -> Vec<UserId> {
        block_on(
            self.client
                .call(operations::list_blocks(&ListBlocksQuery::default())),
        )
        .expect("reading the blocks")
        .data
        .into_iter()
        .map(|block| block.user)
        .collect()
    }

    /// The account's preference `key`, as the deployment holds it.
    fn preference(&self, key: &str) -> Option<Value> {
        block_on(
            self.client
                .call(operations::get_preferences(&"@me".to_owned())),
        )
        .expect("reading the preferences")
        .values
        .get(key)
        .cloned()
    }

    /// The level the caller chose for `community` as a whole, as the deployment holds it.
    fn community_level(&self, community: CommunityId) -> Option<NotificationLevel> {
        block_on(self.client.call(operations::list_user_communities(
            &"@me".to_owned(),
            &ListUserCommunitiesQuery {
                include: Some(vec![CommunityInclude::Notifications]),
            },
        )))
        .expect("reading the communities")
        .included
        .notification_settings
        .unwrap_or_default()
        .into_iter()
        .find(|setting| {
            setting.community == Some(community)
                && setting.category.is_none()
                && setting.channel.is_none()
        })
        .map(|setting| setting.level)
    }

    fn nickname_in(&self, owner: &Person, community: CommunityId) -> Option<String> {
        block_on(owner.client.call(operations::get_community_member(
            &community,
            &self.id.0.to_string(),
        )))
        .expect("reading the membership")
        .nickname
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let names: [String; 3] = std::array::from_fn(|_| support::register(&io, &origin));
    let seeded = support::seed_community(&io, &origin, &names[0], &names[1]);
    // One session each for every check, so the drive stays within the deployment's limit of
    // sign-ins.
    let [me, pal, leaver] = names.map(|name| Person::new(&io, &origin, name));
    let community = block_on(me.client.call(operations::get_channel(&seeded.channel)))
        .expect("reading general")
        .community
        .expect("general is a community's");
    block_on(pal.client.call(operations::update_membership(
        &community,
        &request(json!({ "nickname": NICKNAME })),
    )))
    .expect("taking a nickname");
    hand_over(&me, &leaver);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &me.name);
    settle(&mut cx, window, "general's message box", |window| {
        shows_box(window, "general")
    });
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    save(&mut cx, window, &directory, "home");
    large_text(&mut cx, window, &me, community, &directory);

    card_from_a_message(&mut cx, window, &me, &pal, community, &directory);
    card_from_reactors(&mut cx, window, &pal, &directory);
    card_from_members(&mut cx, window, &pal, &directory);
    community_overview(&mut cx, window, &me, community, &directory);
    system_card(&mut cx, window, &me, &directory);
    message_from_the_card(&mut cx, window, &me, &pal, &directory);
    edit_profile(&mut cx, window, &me, &directory);
    presence(&mut cx, window, &me, &directory);
    settings(&mut cx, window, &me, &directory);
    blocked_users(&mut cx, window, &me, &pal, &directory);
    about(&mut cx, window, &directory);
}

/// A channel named past its pane's width, at twice the system's text size: its line is cut short
/// inside the channel list rather than pushing the list wider.
fn large_text(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    community: CommunityId,
    directory: &Path,
) {
    let name = "a-channel-whose-name-runs-on-far-past-the-width-of-the-channel-list";
    block_on(me.client.call(operations::create_channel(&request(json!({
        "community": community, "name": name, "sortIndex": 2, "ty": "text",
    })))))
    .expect("making a long-named channel");
    wait_for(cx, window, name);
    cx.update(|cx| aspen_gpui::system_text_size::set(2., cx));
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "large-text");
    cx.update_window(window, |_, window, _| {
        let edge = window
            .within("sidebar")
            .find("pane-edge")
            .bounds()
            .center()
            .x;
        let rows = window.find_all_by_label(name);
        assert!(!rows.is_empty(), "the long channel is not listed");
        for row in rows {
            assert!(
                row.bounds().right() <= edge,
                "the long channel's row reaches past the channel list: {:?} against {edge:?}",
                row.bounds()
            );
        }
    })
    .unwrap();
    cx.update(|cx| aspen_gpui::system_text_size::set(1., cx));
    linger(cx, window, Duration::from_millis(300));
}

/// The leaver makes a community the caller joins, then deletes their account, which hands the
/// community to the caller and has the system account say so.
fn hand_over(me: &Person, leaver: &Person) {
    let community = block_on(leaver.client.call(operations::create_community(
        &Default::default(),
        &request(json!({ "name": format!("Handed {}", fastrand::u16(..)) })),
    )))
    .expect("making the community")
    .record
    .id;
    let invite = block_on(
        leaver
            .client
            .call(operations::create_invite(&community, &request(json!({})))),
    )
    .expect("inviting");
    block_on(me.client.call(operations::join_community(
        &community,
        &Default::default(),
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining");
    block_on(
        leaver
            .client
            .call(operations::delete_user(&"@me".to_owned())),
    )
    .expect("deleting the account");
}

/// The pal's card, from their name over their newest messages: what it shows the community's
/// owner, blocking them with the second press the first asks for, lifting it, and clearing the
/// nickname they chose.
fn card_from_a_message(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    pal: &Person,
    community: CommunityId,
    directory: &Path,
) {
    let show = tr::profile::show(NICKNAME);
    settle(cx, window, &show, |window| shows(window, &show));
    cx.update_window(window, |_, window, cx| {
        let newest = window
            .find_all_by_label(&show)
            .into_iter()
            .next_back()
            .expect("a name over the pal's messages");
        click(window, &newest, cx);
    })
    .unwrap();
    card_of(cx, window, NICKNAME);
    capitals(cx, window, "card-roles-heading", &tr::profile::roles());
    save(cx, window, directory, "card-message");
    // The picture is as wide as the card less its dots, which stand beside it, the names
    // beneath it: some 210 pixels down in an 18rem card.
    let menu = tr::user_menu::label(NICKNAME);
    cx.update_window(window, |_, window, _| {
        let dots = window.find_by_label(&menu).bounds();
        let heading = window
            .find_all_by_label(NICKNAME)
            .into_iter()
            .find(|element| within(element, "card-name"))
            .expect("the card's heading")
            .bounds();
        assert!(
            heading.top() - dots.top() > px(200.),
            "the picture above the names is not as wide as the card: dots at {dots:?}, \
             names at {heading:?}"
        );
    })
    .unwrap();
    press_label(cx, window, &menu);
    // The dots open the pal's whole menu, moderation included, less their profile, which is
    // the card.
    wait_for(cx, window, &tr::user_menu::copy_username());
    cx.update_window(window, |_, window, _| {
        assert!(shows(window, &tr::user_menu::remove()));
        assert!(!shows(window, &tr::user_menu::profile()));
    })
    .unwrap();
    save(cx, window, directory, "card-menu");
    press(cx, window, "escape");
    settle(cx, window, "the card's menu closed", |window| {
        !shows(window, &tr::user_menu::copy_username())
    });
    assert!(
        cx.update_window(window, |_, window, _| card_open(window))
            .unwrap(),
        "closing the menu closed the card"
    );
    // A profile is reported by the name its owner chose, not the nickname over it.
    for offered in [
        tr::blocking::block(),
        tr::reports::report_profile_label(&pal.name),
        tr::reports::report_nickname(),
        tr::profile::clear_nickname_label(NICKNAME),
        tr::members::ban_heading(NICKNAME),
    ] {
        assert!(
            cx.update_window(window, |_, window, _| shows(window, &offered))
                .unwrap(),
            "the owner is not offered {offered}"
        );
    }

    press_label(cx, window, &tr::blocking::block());
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "card-block-confirm");
    // What asks again is brought into view as it appears, below the fold of a card this tall.
    let (confirming, card) = cx
        .update_window(window, |_, window, _| {
            (
                window.find_by_label(&tr::blocking::block()).bounds(),
                support::drive::dialog_surface(window)
                    .expect("the card")
                    .bounds(),
            )
        })
        .unwrap();
    assert!(
        confirming.top() >= card.top() && confirming.bottom() <= card.bottom(),
        "Block's confirmation {confirming:?} lies outside the card {card:?}"
    );
    press_label(cx, window, &tr::blocking::block());
    until_held(
        cx,
        window,
        "the block",
        || me.blocks(),
        |held| held.contains(&pal.id),
    );
    wait_for(cx, window, &tr::blocking::unblock());
    save(cx, window, directory, "card-blocked");
    press_label(cx, window, &tr::blocking::unblock());
    until_held(
        cx,
        window,
        "the block lifted",
        || me.blocks(),
        |held| !held.contains(&pal.id),
    );
    wait_for(cx, window, &tr::blocking::block());

    press_label(cx, window, &tr::profile::clear_nickname_label(NICKNAME));
    until_held(
        cx,
        window,
        "the nickname cleared",
        || pal.nickname_in(me, community),
        Option::is_none,
    );
    card_of(cx, window, &pal.name);
    save(cx, window, directory, "card-nickname-cleared");
    press(cx, window, "escape");
    settle(cx, window, "the card closed", |window| !card_open(window));
}

/// The pal's card from the people who reacted with 🚀 to the seeded conversation's last message,
/// over the reactions' dialog.
fn card_from_reactors(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    pal: &Person,
    directory: &Path,
) {
    let chip = tr::react_with("🚀");
    wait_for(cx, window, &chip);
    cx.update_window(window, |_, window, cx| {
        let at = window.find_by_label(&chip).bounds().center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
    click_where(cx, window, &tr::profile::show(&pal.name), |element| {
        within(element, "reactor")
    });
    card_of(cx, window, &pal.name);
    save(cx, window, directory, "card-reactor");
    press(cx, window, "escape");
    press(cx, window, "escape");
    settle(cx, window, "the reactions closed", |window| {
        !shows(window, &tr::profile::show(&pal.name))
            || !window
                .find_all_by_label(&tr::profile::show(&pal.name))
                .iter()
                .any(|element| within(element, "reactor"))
    });
}

/// The pal's card from the community's members, over its settings.
fn card_from_members(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    pal: &Person,
    directory: &Path,
) {
    press_label(cx, window, &tr::community_settings::open());
    click_community_tab(cx, window, &tr::community_settings::members_tab());
    click_where(cx, window, &tr::profile::show(&pal.name), |element| {
        within(element, "member-name")
    });
    card_of(cx, window, &pal.name);
    save(cx, window, directory, "card-member");
    press(cx, window, "escape");
    press(cx, window, "escape");
    settle(cx, window, "the settings closed", |window| {
        community_tab(window, &tr::community_settings::members_tab()).is_none()
    });
}

/// The community's Overview, which the caller owns: its icon offered, how much of it the caller is
/// told of chosen, and a nickname of their own taken and cleared, which asks before a typed one
/// is lost.
fn community_overview(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    community: CommunityId,
    directory: &Path,
) {
    press_label(cx, window, &tr::community_settings::open());
    wait_for(cx, window, &tr::change_community_icon());
    wait_for(cx, window, &tr::notifications::notify_me());
    click_where(cx, window, &tr::notifications::levels::tags(), |element| {
        within(element, "community-notifications")
    });
    until_held(
        cx,
        window,
        "the community's level",
        || me.community_level(community),
        |level| *level == Some(NotificationLevel::Tags),
    );
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "overview-notifications");

    let community_name = block_on(me.client.call(operations::get_community(
        &community,
        &operations::GetCommunityQuery { include: None },
    )))
    .expect("reading the community")
    .data
    .name;
    let field = tr::profile::nickname_in(&community_name);
    reveal_in(cx, window, &field, |window| {
        window.try_find("community-settings-panel")
    });
    type_into(cx, window, &field, "Captain");
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "overview-nickname");
    // Typed and not saved, it is asked about before the settings close.
    press(cx, window, "escape");
    wait_for(cx, window, &tr::unsaved::discard());
    save(cx, window, directory, "overview-nickname-unsaved");
    press(cx, window, "escape");
    settle(cx, window, "the question gone", |window| {
        !shows(window, &tr::unsaved::discard())
    });
    press_label(cx, window, &tr::profile::save_nickname());
    until_held(
        cx,
        window,
        "the nickname taken",
        || me.nickname_in(me, community),
        |nickname| nickname.as_deref() == Some("Captain"),
    );
    press_label(cx, window, &tr::profile::clear_my_nickname());
    until_held(
        cx,
        window,
        "the nickname cleared",
        || me.nickname_in(me, community),
        Option::is_none,
    );
    // Typed and put away with its tab, it is not asked about, as the TypeScript client's tabs
    // unmount the form: the settings close at once.
    type_into(cx, window, &field, "Mate");
    support::drive::click_community_tab(cx, window, &tr::community_settings::members_tab());
    linger(cx, window, Duration::from_millis(300));
    press(cx, window, "escape");
    settle(cx, window, "the settings closed unasked", |window| {
        support::drive::community_tab(window, &tr::community_settings::members_tab()).is_none()
            && !shows(window, &tr::unsaved::discard())
    });
}

/// The system account's card, from the header of its DM: marked as the system's, offering no
/// way to message, block, or report it.
fn system_card(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    directory: &Path,
) {
    let notices = until_held(
        cx,
        window,
        "the system account's notice",
        || {
            block_on(
                me.client
                    .call(operations::list_dms(&ListDmsQuery::default())),
            )
            .expect("listing the DMs")
            .data
        },
        |dms| !dms.is_empty(),
    );
    let system = notices[0]
        .recipients
        .iter()
        .copied()
        .find(|user| *user != me.id)
        .expect("the system account");
    let system = block_on(me.client.call(operations::get_user(&system.0.to_string())))
        .expect("reading the system account");
    assert!(system.system, "the notice is the system account's");
    let name = aspen_client_core::identity::shown_name(&system).to_owned();
    open_dms(cx, window);
    cx.update_window(window, |_, window, cx| {
        let row = window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|row| row.label().is_some_and(|label| label.starts_with(&name)))
            .expect("the notice's DM");
        click(window, &row, cx);
    })
    .unwrap();
    click_where(cx, window, &tr::profile::show(&name), |element| {
        within(element, "channel-heading")
    });
    card_of(cx, window, &name);
    wait_for(cx, window, &tr::system::badge());
    badged(cx, window, "card-system");
    for withheld in [
        tr::profile::message(),
        tr::blocking::block(),
        tr::reports::report_profile_label(&name),
    ] {
        let offered = |window: &mut Window| {
            window
                .find_all_by_label(&withheld)
                .iter()
                .any(|found| !is_message_box(found))
        };
        assert!(
            !cx.update_window(window, |_, window, _| offered(window))
                .unwrap(),
            "the system account's card offers {withheld}"
        );
    }
    save(cx, window, directory, "card-system");
    press(cx, window, "escape");
    settle(cx, window, "the card closed", |window| !card_open(window));
}

/// Checks that the element `id` names reads `words`, and draws them in capitals, as the
/// TypeScript client's `uppercase` shows them.
fn capitals(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: &str, words: &str) {
    settle(cx, window, id, |window| {
        window
            .elements()
            .iter()
            .any(|element| within(element, id) && element.label() == Some(words))
    });
    cx.update_window(window, |_, window, _| {
        let drawn: Vec<String> = gpui_kit::base::test_support::texts(window)
            .iter()
            .filter(|text| {
                text.path().iter().any(|on| match on {
                    ElementId::Name(name) => name.as_ref() == id,
                    _ => false,
                })
            })
            .map(|text| text.text().to_owned())
            .collect();
        assert_eq!(drawn, [words.to_uppercase()], "{id} draws {drawn:?}");
    })
    .unwrap();
}

/// Checks the Bot or System badge `id` names, as the TypeScript client's `BotBadge` draws it: in
/// capitals, 10 pixels high on lines as high (`text-[10px] leading-none`) within a pixel above and
/// below, in the strong accent on the soft one.
fn badged(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: &str) {
    let (badge, words, scale, strong, ink) = cx
        .update_window(window, |_, window, cx| {
            let badge = window.find(id.to_owned());
            let words = badge.label().expect("the badge's name").to_owned();
            let tokens = cx.tokens();
            (
                badge.bounds(),
                words,
                window.scale_factor(),
                tokens.accent_strong,
                tokens.ink,
            )
        })
        .unwrap();
    capitals(cx, window, id, &words);
    assert!(
        (badge.size.height - px(12.)).abs() <= px(0.5),
        "the badge is {:?} high, not a 10px line and a pixel above and below",
        badge.size.height
    );
    let shot = cx.capture_screenshot(window).unwrap();
    let channels = |color: Rgba| [color.r, color.g, color.b].map(|c| c * 255.);
    let distance = |pixel: &image::Rgba<u8>, to: [f32; 3]| {
        (0..3)
            .map(|c| (f32::from(pixel.0[c]) - to[c]).abs())
            .fold(0., f32::max)
    };
    let (strong, ink) = (channels(strong), channels(ink));
    let device = |at: Pixels| (f32::from(at) * scale) as u32;
    let nearest = (device(badge.left())..device(badge.right()))
        .flat_map(|x| (device(badge.top())..device(badge.bottom())).map(move |y| (x, y)))
        .map(|(x, y)| shot.get_pixel(x, y))
        .min_by(|a, b| distance(a, strong).total_cmp(&distance(b, strong)))
        .expect("the badge is on the window");
    assert!(
        distance(nearest, strong) <= 24. && distance(nearest, strong) < distance(nearest, ink),
        "the badge's letters are drawn {:?}, not the strong accent {strong:?}",
        nearest.0
    );
}

/// Back to the seeded community's general channel.
fn open_general(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| {
        let community = window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|row| {
                row.label()
                    .is_some_and(|label| label.starts_with("Screens "))
            })
            .expect("the seeded community on the rail");
        click(window, &community, cx);
    })
    .unwrap();
    settle(cx, window, "general's message box", |window| {
        shows_box(window, "general")
    });
}

/// Message on the pal's card opens their DM, made then; their name in its header opens the card
/// again.
fn message_from_the_card(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    pal: &Person,
    directory: &Path,
) {
    open_general(cx, window);
    let show = tr::profile::show(&pal.name);
    cx.update_window(window, |_, window, cx| {
        let newest = window
            .find_all_by_label(&show)
            .into_iter()
            .next_back()
            .expect("a name over the pal's messages");
        click(window, &newest, cx);
    })
    .unwrap();
    click_where(cx, window, &tr::profile::message(), |found| {
        !is_message_box(found)
    });
    settle(cx, window, "the DM's message box", |window| {
        shows_box(window, BoxOf::Dm(&pal.name))
    });
    until_held(
        cx,
        window,
        "the DM",
        || {
            block_on(
                me.client
                    .call(operations::list_dms(&ListDmsQuery::default())),
            )
            .expect("listing the DMs")
            .data
        },
        |dms| dms.iter().any(|dm| dm.recipients.contains(&pal.id)),
    );
    save(cx, window, directory, "card-messaged");
    click_where(cx, window, &show, |element| {
        within(element, "channel-heading")
    });
    card_of(cx, window, &pal.name);
    save(cx, window, directory, "card-dm-header");
    press(cx, window, "escape");
    settle(cx, window, "the card closed", |window| !card_open(window));
}

/// A picture to give the profile: wider than tall, so the crop has somewhere to move.
fn picture() -> PathBuf {
    let path = std::env::temp_dir().join("aspen-profiles-picture.png");
    let image = image::RgbImage::from_fn(640, 400, |x, y| {
        image::Rgb([(x * 255 / 640) as u8, (y * 255 / 400) as u8, 160])
    });
    image.save(&path).expect("writing the picture");
    path
}

/// Edits the caller's profile: a display name, pronouns, a status, a bio, and a picture
/// dropped on its field and cropped.
fn edit_profile(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    directory: &Path,
) {
    press_label(cx, window, &tr::profile::edit());
    wait_for(cx, window, &tr::profile::display_name());
    save(cx, window, directory, "edit-profile");
    retype(cx, window, &tr::profile::display_name(), "Ånya Ödegaard");
    retype(cx, window, &tr::profile::pronouns(), "she/her");
    retype(cx, window, &tr::profile::status(), "Testing cards");
    retype(
        cx,
        window,
        &tr::profile::bio(),
        "Writes the GPUI client's drivers.",
    );

    let over = cx
        .update_window(window, |_, window, _| {
            window
                .find_by_label(&tr::profile::change_avatar())
                .bounds()
                .center()
        })
        .unwrap();
    let path = picture();
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(
            PlatformInput::FileDrop(FileDropEvent::Entered {
                position: over,
                paths: ExternalPaths(vec![path].into()),
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::FileDrop(FileDropEvent::Submit { position: over }),
            cx,
        );
    })
    .unwrap();
    wait_for(cx, window, &tr::crop::r#use());
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "crop");
    press_label(cx, window, &tr::crop::r#use());
    wait_for(cx, window, &tr::profile::remove_avatar());
    save(cx, window, directory, "edit-profile-filled");
    press_label(cx, window, &tr::save());
    let held = until_held(
        cx,
        window,
        "the profile",
        || me.record(),
        |user| user.display_name.as_deref() == Some("Ånya Ödegaard"),
    );
    assert_eq!(held.pronouns.as_deref(), Some("she/her"));
    assert_eq!(
        held.status.as_ref().map(|status| status.text.as_str()),
        Some("Testing cards")
    );
    assert_eq!(
        held.bio.as_deref(),
        Some("Writes the GPUI client's drivers.")
    );
    assert!(held.icon.is_some(), "the picture was not kept");
    settle(cx, window, "the editor closed", |window| {
        !shows(window, &tr::profile::display_name())
    });
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "profile-saved");
}

/// Chooses away for an hour from the presence menu, then online again.
fn presence(cx: &mut HeadlessAppContext, window: AnyWindowHandle, me: &Person, directory: &Path) {
    let held = || {
        block_on(me.client.call(operations::read_presence_override()))
            .expect("reading the presence override")
    };
    let hour = DURATIONS[2];
    press_label(
        cx,
        window,
        &tr::presence::change(status_name(UserOnlineStatus::Online)),
    );
    wait_for(cx, window, &status_choice(UserOnlineStatus::Away));
    save(cx, window, directory, "presence-menu");
    press_label(cx, window, &status_choice(UserOnlineStatus::Away));
    wait_for(cx, window, &duration_name(hour));
    save(cx, window, directory, "presence-durations");
    press_label(cx, window, &duration_name(hour));
    let away = until_held(cx, window, "away", held, |state| {
        state.presence_override == Some(PresenceOverride::Away)
    });
    assert!(away.until.is_some(), "away for an hour does not end");
    let change = tr::presence::change(status_name(UserOnlineStatus::Away));
    wait_for(cx, window, &change);
    save(cx, window, directory, "presence-away");
    press_label(cx, window, &change);
    wait_for(cx, window, &status_name(UserOnlineStatus::Online));
    save(cx, window, directory, "presence-menu-away");
    press_label(cx, window, &status_name(UserOnlineStatus::Online));
    until_held(cx, window, "online", held, |state| {
        state.presence_override.is_none()
    });
}

/// Changes each setting, checking what the deployment holds of the account's and what this
/// install shows of its own.
fn settings(cx: &mut HeadlessAppContext, window: AnyWindowHandle, me: &Person, directory: &Path) {
    press_label(cx, window, &tr::settings::title());
    show_section(cx, window, Section::Language);
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "settings");

    // The language, to each pseudo-locale and back; every label read from here on is in the
    // language shown.
    for (choice, screen) in [
        (ACCENTED, "settings-accented"),
        (MIRRORED, "settings-mirrored"),
    ] {
        let name = match choice {
            ACCENTED => tr::settings::pseudo_accented(),
            _ => tr::settings::pseudo_mirrored(),
        };
        choose_language(cx, window, &name);
        until_held(
            cx,
            window,
            "the language",
            || me.preference(&LANGUAGE.key),
            |held| held.as_ref() == Some(&json!(choice)),
        );
        linger(cx, window, Duration::from_millis(300));
        save(cx, window, directory, screen);
    }
    choose_language(cx, window, "English");
    until_held(
        cx,
        window,
        "English",
        || me.preference(&LANGUAGE.key),
        |held| held.as_ref() == Some(&json!("en")),
    );

    let look = |cx: &mut HeadlessAppContext| cx.update(|cx| cx.global::<Look>().choices);
    choose_in_settings(
        cx,
        window,
        Section::Appearance,
        "settings-palette",
        &tr::palettes::dusk(),
    );
    settle(cx, window, "Dusk", |_| true);
    assert_eq!(look(cx).palette, Palette::Dusk);
    press_in_settings(cx, window, Section::Appearance, &tr::theme_modes::light());
    settle(cx, window, "light", |_| true);
    assert_eq!(look(cx).scheme, SchemeChoice::Light);
    press_in_settings(cx, window, Section::Appearance, &tr::contrast_modes::more());
    settle(cx, window, "more contrast", |_| true);
    assert_eq!(look(cx).contrast, ContrastChoice::More);
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "settings-more-contrast");
    press_in_settings(
        cx,
        window,
        Section::Appearance,
        &tr::contrast_modes::standard(),
    );
    press_in_settings(cx, window, Section::Appearance, &tr::theme_modes::dark());
    settle(cx, window, "dark", |_| true);
    assert_eq!(look(cx).contrast, ContrastChoice::Standard);

    // 20px, the fourth of the sizes.
    slide_in_settings(cx, window, &tr::settings::message_text_size(), 3, 3.);
    until_held(
        cx,
        window,
        "the text size",
        || me.preference(&MESSAGE_TEXT_SIZE.key),
        |held| held.as_ref() == Some(&json!(20)),
    );
    slide_in_settings(cx, window, &tr::settings::message_spacing(), 1, 1.);
    until_held(
        cx,
        window,
        "the spacing",
        || me.preference(&MESSAGE_SPACING.key),
        |held| held.as_ref() == Some(&json!(1.2)),
    );
    // One and a half times the normal speed, six quarters from off.
    slide_in_settings(cx, window, &tr::settings::motion_speed(), 6, 1.5);
    until_held(
        cx,
        window,
        "the animation speed",
        || me.preference(&MOTION_SPEED.key),
        |held| held.as_ref() == Some(&json!(1.5)),
    );
    // The deployment may hold it before the app has its answer.
    let started = std::time::Instant::now();
    loop {
        let scale = cx.update(|cx| cx.motion_scale());
        if (scale - 1. / 1.5).abs() < 1e-6 {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the speed chosen stretches every animation by its inverse, not {scale}"
        );
        linger(cx, window, Duration::from_millis(100));
    }
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "settings-appearance");

    // The device's own: shown as changed, kept on this install.
    for (section, label) in [
        (Section::Notifications, tr::notifications::desktop()),
        (Section::Notifications, tr::notifications::sounds()),
        (Section::Appearance, tr::settings::name_colors()),
    ] {
        reveal_in_settings(cx, window, section, &label);
        let before = cx
            .update_window(window, |_, window, _| {
                window.find_by_label(&label).checked()
            })
            .unwrap();
        press_label(cx, window, &label);
        settle(cx, window, &label, |window| {
            window.find_by_label(&label).checked() != before
        });
    }

    // The account's own, on by default, turned off.
    for (section, label, key) in [
        (
            Section::Messages,
            tr::settings::emoticon_emoji(),
            &EMOTICON_EMOJI.key,
        ),
        (
            Section::Privacy,
            tr::settings::typing_notices(),
            &TYPING_NOTICES.key,
        ),
    ] {
        press_in_settings(cx, window, section, &label);
        until_held(
            cx,
            window,
            &label,
            || me.preference(key),
            |held| held.as_ref() == Some(&json!(false)),
        );
    }
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "settings-changed");
    press(cx, window, "escape");
    settle(cx, window, "Settings closed", |window| {
        window.try_find("settings").is_none()
    });
}

/// Blocked users in Settings: found by a search that ignores case and accents, and unblocked.
fn blocked_users(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    me: &Person,
    pal: &Person,
    directory: &Path,
) {
    block_on(me.client.call(operations::block_user(&pal.id))).expect("blocking");
    press_label(cx, window, &tr::settings::title());
    let show = tr::blocking::show_blocked(1);
    press_in_settings(cx, window, Section::Privacy, &show);
    let listed = |window: &Window| {
        window
            .find_all_by_label(&pal.name)
            .iter()
            .any(|element| within(element, "blocked-user"))
    };
    settle(cx, window, "the blocked", |window| listed(window));
    retype(cx, window, &tr::blocking::search(), "nobody by this name");
    settle(cx, window, "none found", |window| !listed(window));
    save(cx, window, directory, "blocked-none-match");
    retype(
        cx,
        window,
        &tr::blocking::search(),
        &pal.name.to_uppercase(),
    );
    settle(cx, window, "the pal found", |window| listed(window));
    save(cx, window, directory, "blocked-users");
    click_where(cx, window, &tr::blocking::unblock(), |element| {
        within(element, "blocked-user")
    });
    until_held(
        cx,
        window,
        "the block lifted",
        || me.blocks(),
        |held| !held.contains(&pal.id),
    );
    settle(cx, window, "the list emptied", |window| !listed(window));
    save(cx, window, directory, "blocked-unblocked");
    press(cx, window, "escape");
    press(cx, window, "escape");
    settle(cx, window, "Settings closed", |window| {
        window.try_find("settings").is_none()
    });
}

/// About Aspen, from Settings' foot.
fn about(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    press_label(cx, window, &tr::settings::title());
    press_label(cx, window, &tr::about::heading());
    wait_for(cx, window, &tr::about::read_license());
    linger(cx, window, Duration::from_secs(1));
    save(cx, window, directory, "about");
}
