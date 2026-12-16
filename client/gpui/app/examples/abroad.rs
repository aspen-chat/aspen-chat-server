//! Drives what an account signed in to several deployments sees across them, headlessly, against
//! two running deployments that federate, checking what each holds after each step and saving a
//! PNG of each state:
//! `cargo run -p aspen_gpui --example abroad -- <home origin> <other origin> <directory>`.
//!
//! The account is signed in at the other deployment from its home before the app opens, so the
//! app signs in there as it starts and shows the other deployment's community on its rail.
//! Each step changes something on one deployment, over REST as another device would, while the
//! app stays open, and checks what the app shows on the other:
//!
//! - **Blocks**: someone blocked at home is marked blocked on their own deployment's card, and
//!   someone blocked there is marked blocked on the home's; lifting each takes the mark away.
//! - **Rings**: a call in a DM on the other deployment rings the app while it shows the home;
//!   accepting shows that deployment's DM and joins its call there.
//! - **Status**: what the user chooses to show from the user bar's menu is set on both
//!   deployments, and so is going back to online.
//!
//! Both deployments must allow registration without an invite, let their users sign in at each
//! other (`aspen-ul settings set --users-emigration open --users-immigration open`), and be
//! reached over HTTPS: run the driver with `SSL_CERT_FILE` naming a bundle that trusts their
//! certificates.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_core::presence::{DURATIONS, duration_name, status_name};
use aspen_client_io::Io;
use aspen_client_webrtc::Audio;
use aspen_gpui::calls::engine::CallEngine;
use aspen_wire::message_enum::Community;
use aspen_wire::user::{PresenceOverride, UserOnlineStatus};
use aspen_wire::{ChannelId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use support::drive::{click, linger, press, save, sign_in, within};
use voice_client::sounds::SoundCue;
use voice_client::state::{CallObserver, CallState};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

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
        if started.elapsed() > Duration::from_secs(30) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            panic!("the screen never showed {what}");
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

/// Waits until a control labelled `label` is drawn, then clicks the last drawn of that label.
fn press_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    wait_for(cx, window, label);
    cx.update_window(window, |_, window, cx| {
        let found = window
            .find_all_by_label(label)
            .into_iter()
            .next_back()
            .unwrap();
        click(window, &found, cx);
    })
    .unwrap();
}

/// Runs the app, real time passing, until what `read` reads holds, as `holds` judges it.
fn until_held<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut read: impl FnMut() -> T,
    holds: impl Fn(&T) -> bool,
) -> T {
    let started = Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(200));
        let value = read();
        if holds(&value) {
            return value;
        }
        if started.elapsed() > Duration::from_secs(30) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            panic!("the deployments never held {what}");
        }
    }
}

/// The host and port of `origin`, as deployments name each other.
fn domain_of(origin: &str) -> String {
    let url = url::Url::parse(origin).expect("an origin");
    match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap()),
        None => url.host_str().unwrap().to_owned(),
    }
}

/// A community made by `owner`, with an invite to it.
fn community_with_invite(owner: &Client, name: &str) -> (Community, String) {
    let community = block_on(owner.call(operations::create_community(&request(json!({
        "name": name,
    })))))
    .expect("making the community");
    let invite = block_on(owner.call(operations::create_invite(
        &community.id,
        &request(json!({})),
    )))
    .expect("inviting")
    .code;
    (community, invite)
}

/// Joins `community` as `who` with the invite `code`.
fn join(who: &Client, community: &Community, code: &str) {
    block_on(who.call(operations::join_community(
        &community.id,
        &request(json!({ "inviteCode": code })),
    )))
    .expect("joining");
}

/// Posts `content` in `channel` as `who`.
fn post(who: &Client, channel: ChannelId, content: &str) {
    block_on(who.call(operations::create_message(
        &channel,
        &request(json!({ "content": content })),
    )))
    .expect("posting");
}

/// `home`'s user signed in at the deployment at `origin` by an assertion their home signs, as
/// the app signs in there; the id they have there.
fn signed_in_abroad(io: &Io, home: &Client, origin: &str) -> (Client, UserId) {
    let abroad = support::client(io, origin);
    let issued = block_on(home.issue_assertion(&domain_of(origin))).expect("an assertion");
    let session = block_on(abroad.sign_in_with_assertion(issued.assertion, None))
        .expect("signing in from home");
    (abroad, session.user_id)
}

/// Blocks `user` as `who`, or lifts the block.
fn set_blocked(who: &Client, user: UserId, blocked: bool) {
    if blocked {
        block_on(who.call(operations::block_user(&user))).expect("blocking");
    } else {
        block_on(who.call(operations::unblock_user(&user))).expect("unblocking");
    }
}

/// Whether a card is open.
fn card_open(window: &Window) -> bool {
    window
        .elements()
        .iter()
        .any(|element| within(element, "card-name"))
}

/// Opens the card of `name` from their newest message's name shown.
fn open_card(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    press_label(cx, window, &tr::profile::show(name));
    settle(cx, window, &format!("{name}'s card"), |window| {
        card_open(window)
    });
}

fn close_card(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    press(cx, window, "escape");
    settle(cx, window, "the card closed", |window| !card_open(window));
}

/// Waits until the open card marks its person blocked, or not, as `blocked` says. The card's
/// control offers Block either way: a block made on another deployment is not this one's to
/// lift.
fn card_blocked(cx: &mut HeadlessAppContext, window: AnyWindowHandle, blocked: bool) {
    let what = if blocked {
        "the card marked blocked"
    } else {
        "the card unmarked"
    };
    settle(cx, window, what, |window| {
        shows(window, &tr::blocking::blocked()) == blocked
            && shows(window, &tr::blocking::block())
            && !shows(window, &tr::blocking::unblock())
    });
}

/// Whether `row`'s label names `name`, followed by its marks, if any.
fn names(row: &ElementSnapshot, name: &str) -> bool {
    row.label()
        .is_some_and(|label| label == name || label.starts_with(&format!("{name}, ")))
}

/// Chooses the rail's row named `name` (followed by its marks, if any), and waits for its
/// conversation.
fn choose(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    settle(cx, window, name, |window| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .any(|row| names(row, name))
    });
    cx.update_window(window, |_, window, cx| {
        let row = window
            .find_all_by_role(Role::ListBoxOption)
            .into_iter()
            .find(|row| names(row, name))
            .unwrap();
        click(window, &row, cx);
    })
    .unwrap();
    settle(cx, window, "the community chosen", |window| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .any(|row| names(row, name) && row.selected() == Some(true))
            && shows(window, &tr::message_placeholder("general"))
    });
}

fn main() {
    let mut args = std::env::args().skip(1);
    let home_origin = args.next().expect("the home deployment's origin");
    let other_origin = args.next().expect("the other deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let other_domain = domain_of(&other_origin);

    // The account, and the host of a community on the other deployment, who signs in at the
    // account's home too and joins a community there.
    let me = support::register(&io, &home_origin);
    let me_home = support::signed_in(&io, &home_origin, &me);
    let host = support::register(&io, &other_origin);
    let host_far = support::signed_in(&io, &other_origin, &host);
    let (host_home, host_at_home) = signed_in_abroad(&io, &host_far, &home_origin);
    let host_far_id = block_on(host_far.call(operations::get_user(&"@me".to_owned())))
        .expect("reading the host")
        .id;

    let home_name = format!("Home base {}", fastrand::u16(..));
    let (home_community, home_invite) = community_with_invite(&me_home, &home_name);
    join(&host_home, &home_community, &home_invite);
    post(
        &host_home,
        support::default_channel(&home_community),
        "Visiting from far away",
    );
    let far_name = format!("Over there {}", fastrand::u16(..));
    let (far_community, far_invite) = community_with_invite(&host_far, &far_name);
    post(
        &host_far,
        support::default_channel(&far_community),
        "Welcome to the far side",
    );
    let (me_far, me_far_id) = signed_in_abroad(&io, &me_home, &other_origin);
    join(&me_far, &far_community, &far_invite);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &home_origin, &me);
    let far_row = tr::deployments::community_at(&far_name, &other_domain);
    wait_for(&mut cx, window, &far_row);
    save(&mut cx, window, &directory, "home");

    blocks(
        &mut cx,
        window,
        &directory,
        Blocks {
            me_home: &me_home,
            me_far: &me_far,
            host: &host,
            host_far_id,
            host_at_home,
            home_name: &home_name,
            far_row: &far_row,
        },
    );
    println!("blocks: every step held");

    rings(
        &mut cx, window, &directory, &io, &host_far, &host, me_far_id, &home_name,
    );
    println!("rings: every step held");

    status(&mut cx, window, &directory, &me_home, &me_far);
    println!("status: every step held");
}

/// What the user chooses to show is set on both deployments.
fn status(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
    me_home: &Client,
    me_far: &Client,
) {
    let chosen = |client: &Client| {
        block_on(client.call(operations::read_presence_override()))
            .expect("reading the presence override")
            .presence_override
    };
    let both = |cx: &mut HeadlessAppContext, what: &str, wanted: Option<PresenceOverride>| {
        until_held(
            cx,
            window,
            what,
            || (chosen(me_home), chosen(me_far)),
            |held| *held == (wanted, wanted),
        );
    };
    let hour = DURATIONS[2];
    press_label(
        cx,
        window,
        &tr::presence::change(status_name(UserOnlineStatus::Online)),
    );
    press_label(cx, window, &status_name(UserOnlineStatus::DoNotDisturb));
    press_label(cx, window, &duration_name(hour));
    both(
        cx,
        "do not disturb on both deployments",
        Some(PresenceOverride::DoNotDisturb),
    );
    let change = tr::presence::change(status_name(UserOnlineStatus::DoNotDisturb));
    wait_for(cx, window, &change);
    save(cx, window, directory, "status-dnd-everywhere");
    press_label(cx, window, &change);
    press_label(cx, window, &status_name(UserOnlineStatus::Online));
    both(cx, "online on both deployments", None);
}

/// A call in a DM on the other deployment rings the app showing the home, and accepting it
/// joins the call there.
#[expect(
    clippy::too_many_arguments,
    reason = "the window, and who calls whom on which deployment"
)]
fn rings(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
    io: &Io,
    host_far: &Client,
    host: &str,
    me_far_id: UserId,
    home_name: &str,
) {
    choose(cx, window, home_name);
    let dm: ChannelId = block_on(host_far.call(operations::open_dm(&request(json!({
        "recipients": [me_far_id],
    })))))
    .expect("opening the DM")
    .id;
    let (engine, answering) = CallEngine::start(
        io,
        host_far,
        Audio::Tone {
            hz: 660.,
            played: Arc::new(|_| {}),
            cues: Arc::new(|_| {}),
        },
        Arc::new(Unwatched),
    )
    .expect("the host's call engine starts");
    cx.update(|cx| cx.foreground_executor().spawn(answering).detach());
    engine.join(dm);
    let calling = tr::voice::incoming_call(host);
    wait_for(cx, window, &calling);
    save(cx, window, directory, "ring-from-abroad");
    press_label(cx, window, &tr::voice::accept());
    settle(cx, window, "the call joined abroad", |window| {
        !shows(window, &calling)
            && shows(window, &tr::voice::connected())
            && shows(window, &tr::voice::dm_call_label())
    });
    save(cx, window, directory, "ring-accepted-abroad");
    press_label(cx, window, &tr::voice::leave());
    settle(cx, window, "the call left", |window| {
        !shows(window, &tr::voice::call_bar_label())
    });
    engine.leave();
}

/// The host's call, which the driver does not watch.
struct Unwatched;

impl CallObserver for Unwatched {
    fn state_changed(&self, _: &CallState) {}

    fn play_sound(&self, _: SoundCue) {}
}

/// What the blocks step needs: the account at home and abroad, and the host, by their name and
/// their id on each deployment.
struct Blocks<'a> {
    me_home: &'a Client,
    me_far: &'a Client,
    host: &'a str,
    host_far_id: UserId,
    host_at_home: UserId,
    home_name: &'a str,
    far_row: &'a str,
}

/// A block made on either deployment marks the person blocked on the other, in the open app.
fn blocks(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path, at: Blocks) {
    // Blocked at home: their own deployment's card marks them.
    choose(cx, window, at.far_row);
    open_card(cx, window, at.host);
    card_blocked(cx, window, false);
    set_blocked(at.me_home, at.host_at_home, true);
    card_blocked(cx, window, true);
    save(cx, window, directory, "blocked-at-home-shown-abroad");
    set_blocked(at.me_home, at.host_at_home, false);
    card_blocked(cx, window, false);
    close_card(cx, window);

    // Blocked on their deployment: the home's card marks them, the home believed about who its
    // visitor is.
    choose(cx, window, at.home_name);
    open_card(cx, window, at.host);
    card_blocked(cx, window, false);
    set_blocked(at.me_far, at.host_far_id, true);
    card_blocked(cx, window, true);
    save(cx, window, directory, "blocked-abroad-shown-at-home");
    set_blocked(at.me_far, at.host_far_id, false);
    card_blocked(cx, window, false);
    close_card(cx, window);
}
