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
//! - **Blocks**: someone blocked at home is marked blocked on their own deployment's card and
//!   member list, and someone blocked there is marked blocked on the home's; lifting each takes
//!   the mark away.
//! - **Rings**: a call in a DM on the other deployment rings the app while it shows the home;
//!   accepting shows that deployment's DM and joins its call there. A build without the WebRTC
//!   library cannot call, and fails here, as the other call drivers do.
//! - **Status**: what the user chooses to show from the user bar's menu is set on both
//!   deployments, and so is going back to online.
//! - **DMs**: the DMs of both deployments show in one list, the most recently active first, the
//!   other deployment's named under its title; a message on either moves its DM to the top.
//!   Pressing the other deployment's DM shows it there, and a new message started on the home,
//!   chosen in the picker over the deployment shown, opens the home's.
//! - **Saved**: a message saved on each deployment, over REST, joins the open saved page, the
//!   newest save first, the other deployment's placed on it; going to it shows it there.
//! - **Search**: a search of all servers finds what was said on both, the newest first, and the
//!   other deployment's result goes there.
//! - **Activity**: the feed's All tab lists what was said on both, the newest first, a message
//!   said on the other while it is open joins the top, and going to it shows it there.
//! - **A command's deployments**: an account that uses no other deployment, in a window of its
//!   own, has a command that takes one open in its message box; signing in at the other
//!   deployment from another device offers it there, and leaving it from another device takes it
//!   away for good, from the home's list too, while the app was signing in there itself, the box
//!   untouched between.
//! - **Routes**: an app link to the other deployment's channel, or to its DM, under
//!   `/at/{domain}`, opens it there.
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

use aspen_client_api::operations::{self, CreateMessageAnswer};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_core::presence::{DURATIONS, duration_name, status_name};
use aspen_client_io::Io;
use aspen_client_webrtc::Audio;
use aspen_gpui::calls::engine::CallEngine;
use aspen_wire::message_enum::Community;
use aspen_wire::user::{PresenceOverride, UserOnlineStatus};
use aspen_wire::{ChannelId, MessageId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use support::bots::{make_bot, offered, publish};
use support::drive::{
    BoxOf, click, linger, open_app_link, press, save, shows_box, sign_in, status_choice, type_into,
    type_into_box, within,
};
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
    let community = block_on(owner.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": name,
        })),
    )))
    .expect("making the community")
    .record;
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
        &Default::default(),
        &request(json!({ "inviteCode": code })),
    )))
    .expect("joining");
}

/// Posts `content` in `channel` as `who`; the message's id.
fn post(who: &Client, channel: ChannelId, content: &str) -> MessageId {
    match block_on(who.call(operations::create_message(
        &channel,
        &request(json!({ "content": content })),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("a message was held"),
    }
}

/// `home`'s user signed in at the deployment at `origin` by an assertion their home signs, as
/// the app signs in there; the id they have there.
fn signed_in_abroad(io: &Io, home: &Client, origin: &str) -> (Client, UserId) {
    let abroad = support::client(io, origin);
    let issued = block_on(home.issue_assertion(&domain_of(origin), false)).expect("an assertion");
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
            .find_all_by_role(Role::Link)
            .iter()
            .any(|row| names(row, name))
    });
    cx.update_window(window, |_, window, cx| {
        let row = window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|row| names(row, name))
            .unwrap();
        click(window, &row, cx);
    })
    .unwrap();
    settle(cx, window, "the community chosen", |window| {
        window
            .find_all_by_role(Role::Link)
            .iter()
            .any(|row| names(row, name) && row.selected() == Some(true))
            && shows_box(window, "general")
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
    let me_home_id = block_on(me_home.call(operations::get_user(&"@me".to_owned())))
        .expect("reading the account")
        .id;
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

    choose(&mut cx, window, &home_name);
    let far_dm: ChannelId = block_on(host_far.call(operations::open_dm(&request(json!({
        "recipients": [me_far_id],
    })))))
    .expect("opening the DM")
    .id;
    rings(&mut cx, window, &directory, &io, &host_far, &host, far_dm);
    println!("rings: every step held");

    dms(
        &mut cx,
        window,
        &directory,
        Dms {
            host_home: &host_home,
            host_far: &host_far,
            host: &host,
            me_home_id,
            far_dm,
            other_domain: &other_domain,
        },
    );
    println!("DMs: every step held");

    routes(
        &mut cx,
        window,
        &directory,
        &other_domain,
        &far_community,
        &far_row,
        far_dm,
        &host,
    );
    println!("routes: every step held");

    let kept = saved(
        &mut cx,
        window,
        &directory,
        Saved {
            me_home: &me_home,
            me_far: &me_far,
            host_home: &host_home,
            host_far: &host_far,
            home_general: support::default_channel(&home_community),
            far_general: support::default_channel(&far_community),
            far_row: &far_row,
        },
    );
    println!("saved: every step held");

    search(&mut cx, window, &directory, kept, &home_name, &far_row);
    println!("search: every step held");

    activity(
        &mut cx,
        window,
        &directory,
        Activity {
            host_home: &host_home,
            host_far: &host_far,
            home_general: support::default_channel(&home_community),
            far_general: support::default_channel(&far_community),
            far_row: &far_row,
        },
    );
    println!("activity: every step held");

    status(&mut cx, window, &directory, &me_home, &me_far);
    println!("status: every step held");

    command_deployments(
        &mut cx,
        &directory,
        &io,
        &home_origin,
        &other_origin,
        &other_domain,
    );
    println!("a command's deployments: every step held");
}

/// A command's list of the account's other deployments follows them while it is open: the account
/// begins with none, and gains and loses one from another device.
fn command_deployments(
    cx: &mut HeadlessAppContext,
    directory: &Path,
    io: &Io,
    home_origin: &str,
    other_origin: &str,
    other_domain: &str,
) {
    let name = support::register(io, home_origin);
    let elsewhere = support::signed_in(io, home_origin, &name);
    let (community, _) = community_with_invite(&elsewhere, "One deployment so far");
    let bot = make_bot(&elsewhere, community.id, "far");
    publish(
        io,
        home_origin,
        &bot,
        json!({ "commands": [{
            "name": "visit",
            "description": "Says how a deployment does",
            "parameters": [
                { "name": "where", "description": "Which one", "type": "deploymentHost" },
            ],
        }]}),
    );
    let window = sign_in(cx, io, home_origin, &name);
    settle(cx, window, "the account's own community", |window| {
        shows_box(window, "general")
    });
    // Picked from the list, which shows the box holds the channel's commands.
    type_into_box(cx, window, "general", "/vis");
    settle(cx, window, "the command offered", |window| {
        offered(window).len() == 1
    });
    press(cx, window, "enter");
    let form = |window: &Window| {
        window
            .find_all_by_role(Role::Group)
            .iter()
            .filter_map(|group| group.label())
            .any(|label| label.starts_with("/visit"))
    };
    settle(cx, window, "the command's form", |window| form(window));
    linger(cx, window, Duration::from_millis(500));
    let offers = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| offered(window))
            .unwrap()
    };
    assert_eq!(offers(cx), Vec::<String>::new(), "no deployment to offer");

    signed_in_abroad(io, &elsewhere, other_origin);
    settle(
        cx,
        window,
        "the deployment gained, offered",
        |window| matches!(offered(window).as_slice(), [only] if only.starts_with(other_domain)),
    );
    save(cx, window, directory, "command-deployment-gained");

    block_on(elsewhere.forget_foreign_deployment(other_domain)).expect("leaving the deployment");
    settle(
        cx,
        window,
        "the deployment left, no longer offered",
        |window| offered(window).is_empty() && form(window),
    );
    // The app, following the other device's sign-in there, may be signing in there itself as it
    // is left; that takes it a second or two. Once done, the deployment is left still, at home and
    // in the form.
    linger(cx, window, LEFT_FOR_GOOD);
    let listed = block_on(elsewhere.call(operations::list_foreign_deployments()))
        .expect("listing the other deployments")
        .data;
    assert!(
        listed.is_empty(),
        "the home lists the deployment left again"
    );
    assert_eq!(
        offers(cx),
        Vec::<String>::new(),
        "the deployment left is offered again"
    );
    save(cx, window, directory, "command-deployment-lost");
}

/// Longer than the app takes to sign in at another deployment, in a debug build on a busy
/// machine.
const LEFT_FOR_GOOD: Duration = Duration::from_secs(5);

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
    press_label(cx, window, &status_choice(UserOnlineStatus::DoNotDisturb));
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

/// A call in `dm`, on the other deployment, rings the app showing the home, and accepting it
/// joins the call there.
fn rings(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
    io: &Io,
    host_far: &Client,
    host: &str,
    dm: ChannelId,
) {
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

/// What the DMs step needs: the host on each deployment, by their name, the account's id at
/// home, and the DM the host and the account share on the other deployment.
struct Dms<'a> {
    host_home: &'a Client,
    host_far: &'a Client,
    host: &'a str,
    me_home_id: UserId,
    far_dm: ChannelId,
    other_domain: &'a str,
}

/// The rail's entry for the DMs, named "Direct messages" and then what is unread in them.
fn dms_entry(window: &Window) -> ElementSnapshot {
    window
        .find_all_by_role(Role::Link)
        .into_iter()
        .find(|link| {
            link.label()
                .is_some_and(|label| label.starts_with(&tr::dms::label()))
        })
        .expect("the rail's DMs entry")
}

/// The rows of the DMs with `host`, in the order listed, each with whether it names the
/// deployment `abroad` and whether it is the one open.
fn dm_rows(window: &Window, host: &str, abroad: &str) -> Vec<(bool, bool)> {
    let on = tr::deployments::on_domain("", abroad);
    // The open one-to-one DM's row offers the other person's card, and is named for it.
    let shows_card = tr::profile::show(host);
    window
        .find_all_by_role(Role::Link)
        .into_iter()
        .filter_map(|row| {
            let label = row.label()?;
            (label.starts_with(host) || label.starts_with(&shows_card))
                .then(|| (label.ends_with(&on), row.selected() == Some(true)))
        })
        .collect()
}

/// Every deployment's DMs in one list, each acting on its own deployment.
fn dms(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path, at: Dms) {
    let home_dm: ChannelId = block_on(at.host_home.call(operations::open_dm(&request(json!({
        "recipients": [at.me_home_id],
    })))))
    .expect("opening the DM at home")
    .id;
    post(at.host_home, home_dm, "Hello at home");
    post(at.host_far, at.far_dm, "Hello from far");

    cx.update_window(window, |_, window, cx| {
        let entry = dms_entry(window);
        click(window, &entry, cx);
    })
    .unwrap();
    settle(cx, window, "both DMs, the far one first", |window| {
        dm_rows(window, at.host, at.other_domain)
            .iter()
            .map(|(abroad, _)| *abroad)
            .eq([true, false])
    });
    save(cx, window, directory, "dms-everywhere");

    // A message at home, after the far one, moves the home's DM to the top of the open list.
    post(at.host_home, home_dm, "Still here at home");
    settle(cx, window, "the home's DM first", |window| {
        dm_rows(window, at.host, at.other_domain)
            .iter()
            .map(|(abroad, _)| *abroad)
            .eq([false, true])
    });

    // Pressing the far DM shows it on its deployment.
    cx.update_window(window, |_, window, cx| {
        let on = tr::deployments::on_domain("", at.other_domain);
        let row = window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|row| {
                row.label()
                    .is_some_and(|label| label.starts_with(at.host) && label.ends_with(&on))
            })
            .unwrap();
        click(window, &row, cx);
    })
    .unwrap();
    settle(cx, window, "the far DM open", |window| {
        dm_rows(window, at.host, at.other_domain) == [(false, false), (true, true)]
            && shows_box(window, BoxOf::Dm(at.host))
    });
    save(cx, window, directory, "dm-open-abroad");

    // A new message chooses its deployment, the one shown at first; started on the home, it
    // opens the home's DM.
    press_label(cx, window, &tr::dms::new_message());
    wait_for(cx, window, &tr::dms::start_on());
    settle(cx, window, "the deployment shown chosen", |window| {
        window
            .find_all_by_role(Role::RadioButton)
            .iter()
            .any(|radio| radio.label() == Some(at.other_domain) && radio.selected() == Some(true))
    });
    save(cx, window, directory, "new-message-start-on");
    press_label(cx, window, &tr::dms::home());
    let choice = format!("{} (@{}@{})", at.host, at.host, at.other_domain);
    press_label(cx, window, &choice);
    settle(cx, window, "the host chosen at home", |window| {
        window
            .find_all_by_label(&choice)
            .iter()
            .any(|choice| choice.checked() == Some(true))
    });
    // "Message" in English also labels the far DM's message box, open behind the picker.
    let start = tr::dms::start();
    cx.update_window(window, |_, window, cx| {
        let found = window
            .find_all_by_label(&start)
            .into_iter()
            .filter(|found| found.role() == Some(Role::Button))
            .collect::<Vec<_>>();
        assert_eq!(found.len(), 1, "{} buttons labelled {start}", found.len());
        click(window, &found[0], cx);
    })
    .unwrap();
    settle(cx, window, "the home's DM open", |window| {
        dm_rows(window, at.host, at.other_domain) == [(false, true), (true, false)]
            && shows_box(window, BoxOf::Dm(at.host))
    });
    linger(cx, window, Duration::from_secs(1));
    save(cx, window, directory, "dm-started-at-home");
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

/// A block made on either deployment marks the person blocked on the other, in the open app: on
/// their card, and in the member list beside it.
fn blocks(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path, at: Blocks) {
    // Blocked at home: their own deployment's card and member list mark them.
    choose(cx, window, at.far_row);
    open_card(cx, window, at.host);
    card_blocked(cx, window, false);
    member_blocked(cx, window, at.host_far_id, false);
    set_blocked(at.me_home, at.host_at_home, true);
    card_blocked(cx, window, true);
    member_blocked(cx, window, at.host_far_id, true);
    save(cx, window, directory, "blocked-at-home-shown-abroad");
    set_blocked(at.me_home, at.host_at_home, false);
    card_blocked(cx, window, false);
    member_blocked(cx, window, at.host_far_id, false);
    close_card(cx, window);

    // Blocked on their deployment: the home's card and member list mark them, the home believed
    // about who its visitor is.
    choose(cx, window, at.home_name);
    open_card(cx, window, at.host);
    card_blocked(cx, window, false);
    member_blocked(cx, window, at.host_at_home, false);
    set_blocked(at.me_far, at.host_far_id, true);
    card_blocked(cx, window, true);
    member_blocked(cx, window, at.host_at_home, true);
    save(cx, window, directory, "blocked-abroad-shown-at-home");
    set_blocked(at.me_far, at.host_far_id, false);
    card_blocked(cx, window, false);
    member_blocked(cx, window, at.host_at_home, false);
    close_card(cx, window);
}

/// Waits for the member list to mark `user` blocked, or not.
fn member_blocked(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    user: UserId,
    blocked: bool,
) {
    let what = if blocked {
        "the member list marking them blocked"
    } else {
        "the member list leaving them unmarked"
    };
    let mark = format!("member-blocked-{}", user.0);
    settle(cx, window, what, |window| {
        drawn_at(window, &mark).is_some() == blocked
    });
}

/// App links under `/at/{domain}` open the other deployment's channel and DM there.
#[expect(
    clippy::too_many_arguments,
    reason = "the window, and what the links name on the other deployment"
)]
fn routes(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
    other_domain: &str,
    far_community: &Community,
    far_row: &str,
    far_dm: ChannelId,
    host: &str,
) {
    let general = support::default_channel(far_community);
    open_app_link(
        cx,
        window,
        &format!(
            "aspen://app/at/{other_domain}/communities/{}/channels/{}",
            far_community.id.0, general.0
        ),
    );
    settle(
        cx,
        window,
        "the other deployment's channel open",
        |window| {
            window
                .find_all_by_role(Role::Link)
                .iter()
                .any(|row| names(row, far_row) && row.selected() == Some(true))
                && shows_box(window, "general")
        },
    );
    save(cx, window, directory, "route-channel-abroad");

    open_app_link(
        cx,
        window,
        &format!("aspen://app/at/{other_domain}/dms/{}", far_dm.0),
    );
    settle(cx, window, "the other deployment's DM open", |window| {
        dm_rows(window, host, other_domain)
            .iter()
            .any(|(abroad, current)| *abroad && *current)
            && shows_box(window, BoxOf::Dm(host))
    });
    save(cx, window, directory, "route-dm-abroad");
}

/// What the saved step needs: the account and the host on each deployment, each deployment's
/// community's first channel, and the other's row on the rail.
struct Saved<'a> {
    me_home: &'a Client,
    me_far: &'a Client,
    host_home: &'a Client,
    host_far: &'a Client,
    home_general: ChannelId,
    far_general: ChannelId,
    far_row: &'a str,
}

/// Where the element `id` is drawn among the window's, if it is.
fn drawn_at(window: &Window, id: &str) -> Option<usize> {
    window
        .elements()
        .iter()
        .position(|element| within(element, id))
}

/// Saves made on either deployment join the open saved page, and going to the other's shows it
/// there.
fn saved(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
    at: Saved,
) -> (MessageId, MessageId) {
    let far = post(at.host_far, at.far_general, "Worth keeping, from far");
    let home = post(at.host_home, at.home_general, "Worth keeping, at home");
    press_label(cx, window, &tr::activity::open());
    press_label(cx, window, &tr::saved::open());
    wait_for(cx, window, &tr::saved::none());
    block_on(at.me_far.call(operations::save_message(&far))).expect("saving far");
    block_on(at.me_home.call(operations::save_message(&home))).expect("saving at home");
    let (far_row, home_row) = (format!("listed-{far}"), format!("listed-{home}"));
    settle(cx, window, "both saves, the home's first", |window| {
        matches!(
            (drawn_at(window, &home_row), drawn_at(window, &far_row)),
            (Some(home), Some(far)) if home < far
        )
    });
    save(cx, window, directory, "saved-everywhere");
    let go = format!("go-{far}");
    settle(cx, window, "the far save's way to it", |window| {
        drawn_at(window, &go).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let link = window
            .elements()
            .into_iter()
            .find(|element| within(element, &go))
            .unwrap();
        click(window, &link, cx);
    })
    .unwrap();
    settle(cx, window, "the far message shown there", |window| {
        window
            .find_all_by_role(Role::Link)
            .iter()
            .any(|row| names(row, at.far_row) && row.selected() == Some(true))
    });
    save(cx, window, directory, "saved-gone-abroad");
    (far, home)
}

/// A search of all servers finds the messages said on each, the newest first, and going to the
/// other deployment's shows it there.
fn search(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
    (far, home): (MessageId, MessageId),
    home_name: &str,
    far_row: &str,
) {
    choose(cx, window, home_name);
    press_label(cx, window, &tr::search::open());
    wait_for(cx, window, &tr::search::text());
    type_into(cx, window, &tr::search::text(), "Worth keeping");
    press_label(cx, window, &tr::search::scope_everywhere());
    press_label(cx, window, &tr::search::submit());
    let (far_result, home_result) = (format!("result-{}", far.0), format!("result-{}", home.0));
    settle(
        cx,
        window,
        "both deployments' results, the home's first",
        |window| {
            matches!(
                (drawn_at(window, &home_result), drawn_at(window, &far_result)),
                (Some(home), Some(far)) if home < far
            )
        },
    );
    save(cx, window, directory, "search-everywhere");
    cx.update_window(window, |_, window, cx| {
        let result = window
            .elements()
            .into_iter()
            .find(|element| within(element, &far_result))
            .unwrap();
        click(window, &result, cx);
    })
    .unwrap();
    settle(cx, window, "the far result shown there", |window| {
        window
            .find_all_by_role(Role::Link)
            .iter()
            .any(|row| names(row, far_row) && row.selected() == Some(true))
    });
}

/// What the activity step needs: the host on each deployment, each deployment's community's
/// first channel, and the other's row on the rail.
struct Activity<'a> {
    host_home: &'a Client,
    host_far: &'a Client,
    home_general: ChannelId,
    far_general: ChannelId,
    far_row: &'a str,
}

/// The feed's All tab merges both deployments' messages, the newest first; one said on the
/// other deployment while the feed is open joins the top; going to it shows it there.
fn activity(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path, at: Activity) {
    let home = post(at.host_home, at.home_general, "Said at home, for the feed");
    let far = post(at.host_far, at.far_general, "Said far away, for the feed");
    press_label(cx, window, &tr::activity::open());
    press_label(cx, window, &tr::activity::tab_all());
    let (far_row, home_row) = (format!("listed-{far}"), format!("listed-{home}"));
    settle(
        cx,
        window,
        "both deployments' messages, the far one first",
        |window| {
            matches!(
                (drawn_at(window, &far_row), drawn_at(window, &home_row)),
                (Some(far), Some(home)) if far < home
            )
        },
    );
    save(cx, window, directory, "activity-everywhere");
    let live = post(
        at.host_far,
        at.far_general,
        "Said far away while the feed is open",
    );
    let live_row = format!("listed-{live}");
    settle(
        cx,
        window,
        "the far message said live, at the top",
        |window| {
            matches!(
                (drawn_at(window, &live_row), drawn_at(window, &far_row)),
                (Some(live), Some(far)) if live < far
            )
        },
    );
    save(cx, window, directory, "activity-arrived-abroad");
    let go = format!("go-{far}");
    cx.update_window(window, |_, window, cx| {
        let link = window
            .elements()
            .into_iter()
            .find(|element| within(element, &go))
            .unwrap();
        click(window, &link, cx);
    })
    .unwrap();
    settle(cx, window, "the far message shown there", |window| {
        window
            .find_all_by_role(Role::Link)
            .iter()
            .any(|row| names(row, at.far_row) && row.selected() == Some(true))
    });
    save(cx, window, directory, "activity-gone-abroad");
}
