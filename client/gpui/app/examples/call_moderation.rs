//! Drives a call's moderation, blocks, and ends headlessly against a running deployment and its
//! voice server, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example call_moderation -- http://127.0.0.1:19540 <directory>`.
//! Three accounts share a community with a voice channel: its owner, who acts only through the
//! REST API; the app's user, who holds a role with Manage calls; and a member, who joins the call
//! first from a call engine of their own, speaking a tone and sending a camera. The app's user
//! joins from the channel's menu, then blocks the member, whose camera and voice must leave the
//! call here and whose row is marked, and unblocks them. From the member's menu they server-mute
//! the member, whose engine must hear it, see the mute in community settings' Muted in calls and
//! lift it there, and remove the member from the call. Then the owner server-mutes the app's
//! user, which the call bar must say, and removes them while they choose what to share in the app's
//! own picker, which must close it, sharing nothing, and open the notice saying so; closing that
//! lets the end go. Last the app's user joins muted from the channel's menu and
//! leaves from it. The app's call speaks a tone (`CallAudio`), so the machine's microphone,
//! cameras, and screen are never opened. The deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine, and one
//! with WebRTC.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::{ProblemCode, operations};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_client_webrtc::{Audio, CameraChoice, PlayedLevel};
use aspen_gpui::calls::engine::CallEngine;
use aspen_gpui::calls::live::{CallAudio, CallCamera, CallSources};
use aspen_gpui::calls::source_picker;
use aspen_wire::{ChannelId, CommunityId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::drive::{
    click, click_community_tab, click_label, click_within, linger, no_close_only_buttons, press,
    save, settle, shows_channel, sign_in,
};
use voice_client::sounds::SoundCue;
use voice_client::state::{CallObserver, CallState, EndedReason};

/// A played level at or above this is the other side's tone; silence measures 0.
const HEARD: f64 = 0.05;
/// The most a silenced side may play.
const QUIET: f64 = 0.01;
/// How long a side silenced is let play what was already on its way before it is listened to.
const DRAIN: Duration = Duration::from_millis(1000);
/// How long a silenced side is listened to.
const SILENCE: Duration = Duration::from_millis(1500);

/// The loudest a side has played.
#[derive(Default)]
struct Loudest(Mutex<f64>);

impl Loudest {
    fn sink(self: &Arc<Self>) -> PlayedLevel {
        let loudest = Arc::clone(self);
        Arc::new(move |level| {
            let mut held = loudest.0.lock().unwrap();
            *held = held.max(level);
        })
    }

    fn get(&self) -> f64 {
        *self.0.lock().unwrap()
    }

    fn reset(&self) {
        *self.0.lock().unwrap() = 0.;
    }
}

/// The member's engine's latest snapshot.
#[derive(Default)]
struct Latest(Mutex<CallState>);

impl CallObserver for Latest {
    fn state_changed(&self, state: &CallState) {
        *self.0.lock().unwrap() = state.clone();
    }

    fn play_sound(&self, _cue: SoundCue) {}
}

fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn me(client: &Client) -> UserId {
    client.session().expect("a session").user_id
}

/// Makes the owner's community, which the app's user and the member join, with a voice channel,
/// `Lounge`, and a role with Manage calls that the app's user holds.
fn seed(owner: &Client, app: &Client, member: &Client) -> (CommunityId, ChannelId) {
    let community = block_on(owner.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": format!("Calls {}", fastrand::u16(..)),
        })),
    )))
    .expect("making the community")
    .record
    .id;
    for joiner in [app, member] {
        let invite =
            block_on(owner.call(operations::create_invite(&community, &request(json!({})))))
                .expect("inviting");
        block_on(joiner.call(operations::join_community(
            &community,
            &Default::default(),
            &request(json!({ "inviteCode": invite.code })),
        )))
        .expect("joining");
    }
    let channel = block_on(owner.call(operations::create_channel(&request(json!({
        "community": community, "name": "Lounge", "sortIndex": 1, "ty": "voice",
    })))))
    .expect("making the voice channel")
    .id;
    let role = block_on(owner.call(operations::create_role(
        &community,
        &request(json!({ "name": "Call moderators", "permissions": ["manageCalls"] })),
    )))
    .expect("making a role")
    .id;
    block_on(owner.call(operations::add_member_role(&community, &me(app), &role)))
        .expect("giving the app's user the role");
    (community, channel)
}

/// Whether the community keeps a moderator's mute of `user` in its calls.
fn voice_muted(owner: &Client, community: CommunityId, user: UserId) -> bool {
    match block_on(owner.call(operations::read_voice_mute(&community, &user))) {
        Ok(_) => true,
        Err(error) if error.is(ProblemCode::NotFound) => false,
        Err(error) => panic!("reading a mute: {error:?}"),
    }
}

/// Whether the community's mute of `user` comes to read `muted` within ten seconds. The event
/// that redraws the reader's row is published before the change commits, so a read made just as
/// the row changes may still answer with the state before it.
fn comes_to_be_muted(owner: &Client, community: CommunityId, user: UserId, muted: bool) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if voice_muted(owner, community, user) == muted {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| {
        window.try_find_by_label(label).is_some()
    });
}

fn gone(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| {
        window.try_find_by_label(label).is_none()
    });
}

/// The sidebar, where the people in a call are listed under its channel.
const SIDEBAR: &str = "sidebar";

fn sidebar_shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| {
        window.within(SIDEBAR).try_find_by_label(label).is_some()
    });
}

fn sidebar_gone(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| {
        window.within(SIDEBAR).try_find_by_label(label).is_none()
    });
}

/// Right-clicks the element labelled `label` in the sidebar.
fn right_click_in_sidebar(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    sidebar_shows(cx, window, label);
    cx.update_window(window, |_, window, cx| {
        let center = window
            .within(SIDEBAR)
            .find_by_label(label)
            .bounds()
            .center();
        window.pointer_move(center, None, cx);
        window.pointer_down(center, MouseButton::Right, cx);
        window.pointer_up(center, MouseButton::Right, cx);
    })
    .unwrap();
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let screens = PathBuf::from(args.next().expect("a directory for the screens"));
    std::fs::create_dir_all(&screens).unwrap();
    let io = Io::new().unwrap();
    let names = [(); 3].map(|()| support::register(&io, &origin));
    let [owner_name, app_name, member_name] = &names;
    // One session each for every request, so the drive stays within the deployment's limit of
    // sign-ins.
    let owner = support::signed_in(&io, &origin, owner_name);
    let app_rest = support::signed_in(&io, &origin, app_name);
    let member = support::signed_in(&io, &origin, member_name);
    let (community, channel) = seed(&owner, &app_rest, &member);
    let (app_id, member_id) = (me(&app_rest), me(&member));

    let mut cx = support::drive::app();
    let app_heard = Arc::new(Loudest::default());
    cx.update(|cx| {
        cx.set_global(CallAudio(Audio::Tone {
            hz: 440.,
            played: app_heard.sink(),
            cues: Arc::new(|_| {}),
        }));
        cx.set_global(CallCamera(CameraChoice::Pattern));
        cx.set_global(CallSources(source_picker::fake_sources()));
    });
    let window = sign_in(&mut cx, &io, &origin, app_name);
    shows_channel(&mut cx, window, "Lounge");

    // The member joins first, speaking a tone and sending a camera.
    let member_state = Arc::new(Latest::default());
    let (member_engine, answering) = CallEngine::start(
        &io,
        &member,
        Audio::Tone {
            hz: 660.,
            played: Arc::new(|_| {}),
            cues: Arc::new(|_| {}),
        },
        member_state.clone(),
    )
    .expect("the member's call engine starts");
    cx.update(|cx| cx.foreground_executor().spawn(answering).detach());
    member_engine.join(channel);
    sidebar_shows(&mut cx, window, &tr::voice::speaking(member_name));
    member_engine
        .start_camera(&CameraChoice::Pattern, false)
        .expect("the pattern opens");

    // The channel's menu joins its call, and opens the channel.
    right_click_in_sidebar(&mut cx, window, "Lounge");
    shows(&mut cx, window, &tr::context_menu::join_muted());
    save(&mut cx, window, &screens, "01-channel-menu");
    click_label(&mut cx, window, &tr::voice::join_call());
    shows(&mut cx, window, &tr::voice::connected());
    settle(&mut cx, window, |_| app_heard.get() >= HEARD);
    shows(&mut cx, window, &tr::voice::users_camera(member_name));
    save(&mut cx, window, &screens, "02-in-the-call");

    // Blocked, the member is marked, their camera leaves the call's screen, and their voice is
    // not played; unblocked, they return.
    block_on(app_rest.call(operations::block_user(&member_id))).expect("blocking the member");
    sidebar_shows(&mut cx, window, &tr::blocking::blocked());
    gone(&mut cx, window, &tr::voice::users_camera(member_name));
    linger(&mut cx, window, DRAIN);
    app_heard.reset();
    linger(&mut cx, window, SILENCE);
    assert!(
        app_heard.get() < QUIET,
        "the blocked member still plays at {:.3}",
        app_heard.get()
    );
    save(&mut cx, window, &screens, "03-blocked");
    // Their menu offers no Mute for me, which the block outdoes.
    right_click_in_sidebar(&mut cx, window, &tr::profile::show(member_name));
    shows(&mut cx, window, &tr::user_menu::profile());
    gone(&mut cx, window, &tr::voice::mute_for_me());
    save(&mut cx, window, &screens, "03-blocked-menu");
    press(&mut cx, window, "escape");
    gone(&mut cx, window, &tr::user_menu::profile());
    block_on(app_rest.call(operations::unblock_user(&member_id))).expect("unblocking the member");
    sidebar_gone(&mut cx, window, &tr::blocking::blocked());
    shows(&mut cx, window, &tr::voice::users_camera(member_name));
    settle(&mut cx, window, |_| app_heard.get() >= HEARD);

    // The member's menu, with Manage calls: their volume, Mute for me, and moderation. Server
    // mute reaches their row, and the community keeps it.
    right_click_in_sidebar(&mut cx, window, &tr::profile::show(member_name));
    shows(&mut cx, window, &tr::voice::remove_from_call());
    shows(&mut cx, window, &tr::user_menu::profile());
    save(&mut cx, window, &screens, "04-participant-menu");
    click_label(&mut cx, window, &tr::voice::server_mute());
    sidebar_shows(&mut cx, window, &tr::voice::muted_mark());
    assert!(
        comes_to_be_muted(&owner, community, member_id, true),
        "the community keeps no mute of the member"
    );
    right_click_in_sidebar(&mut cx, window, &tr::profile::show(member_name));
    shows(&mut cx, window, &tr::voice::server_unmute());
    press(&mut cx, window, "escape");
    gone(&mut cx, window, &tr::voice::server_unmute());

    // Community settings' Muted in calls lists the member, and lifts their mute.
    click_label(&mut cx, window, &tr::community_settings::open());
    click_community_tab(&mut cx, window, &tr::community_settings::members_tab());
    shows(&mut cx, window, &tr::members::voice_muted_heading());
    shows(&mut cx, window, &tr::members::lift_voice_mute());
    save(&mut cx, window, &screens, "05-muted-in-calls");
    click_label(&mut cx, window, &tr::members::lift_voice_mute());
    // The button reads Unmuting until the server answers, and the row goes with the event.
    gone(&mut cx, window, &tr::members::lifting_voice_mute());
    gone(&mut cx, window, &tr::members::lift_voice_mute());
    assert!(
        comes_to_be_muted(&owner, community, member_id, false),
        "the member's mute was not lifted"
    );
    press(&mut cx, window, "escape");
    gone(&mut cx, window, &tr::members::voice_muted_heading());

    // Removing the member ends their call.
    right_click_in_sidebar(&mut cx, window, &tr::profile::show(member_name));
    click_label(&mut cx, window, &tr::voice::remove_from_call());
    settle(&mut cx, window, |_| {
        member_state.0.lock().unwrap().ended_reason == Some(EndedReason::Kicked)
    });
    sidebar_gone(&mut cx, window, &tr::profile::show(member_name));
    drop(member_engine);

    // The owner's server mute of the app's user reaches the call bar, which still offers the
    // microphone's choice.
    block_on(owner.call(operations::moderate_voice_participant(
        &channel,
        &app_id,
        &request(json!({ "muted": true })),
    )))
    .expect("muting the app's user");
    shows(&mut cx, window, &tr::voice::server_muted_you());
    shows(&mut cx, window, &tr::voice::microphone_options());
    save(&mut cx, window, &screens, "06-server-muted");

    // Removed by the owner, the app's user is told why, over no picker of what to share in a call
    // they are no longer in; closing the notice by its X lets the end go.
    click_within(&mut cx, window, "call-bar", &tr::voice::share_screen());
    shows(&mut cx, window, &tr::voice::pick_source_heading());
    block_on(owner.call(operations::kick_voice_participant(&channel, &app_id)))
        .expect("removing the app's user");
    shows(&mut cx, window, &tr::voice::kicked_heading());
    gone(&mut cx, window, &tr::voice::pick_source_heading());
    gone(&mut cx, window, &tr::voice::call_bar_label());
    save(&mut cx, window, &screens, "07-removed");
    no_close_only_buttons(&mut cx, window);
    click_label(&mut cx, window, &tr::close());
    gone(&mut cx, window, &tr::voice::kicked_heading());
    // Once closed, the end is acknowledged, and the notice does not open again.
    linger(&mut cx, window, Duration::from_millis(500));
    gone(&mut cx, window, &tr::voice::kicked_heading());

    // With the mute lifted, Join muted joins muted, and Leave leaves.
    block_on(owner.call(operations::delete_voice_mute(&community, &app_id)))
        .expect("lifting the app's user's mute");
    right_click_in_sidebar(&mut cx, window, "Lounge");
    click_label(&mut cx, window, &tr::context_menu::join_muted());
    shows(&mut cx, window, &tr::voice::connected());
    shows(&mut cx, window, &tr::voice::unmute());
    sidebar_shows(&mut cx, window, &tr::voice::muted_mark());
    right_click_in_sidebar(&mut cx, window, "Lounge");
    // The call bar's Leave button shares the label, so the click is held to the open menu.
    cx.update_window(window, |_, window, cx| {
        let item = window
            .within("popup-menu")
            .find_by_label(&tr::voice::leave());
        click(window, &item, cx);
    })
    .unwrap();
    gone(&mut cx, window, &tr::voice::call_bar_label());
    settle(&mut cx, window, |window| {
        window
            .within(SIDEBAR)
            .try_find_by_label(&tr::profile::show(app_name))
            .is_none()
    });
    save(&mut cx, window, &screens, "08-left");
    println!("call moderation driver passed");
}
