//! Drives calls headlessly against a running deployment and its voice server, saving a PNG of
//! each state: `cargo run -p aspen_gpui --example calls -- http://127.0.0.1:19540 <directory>`.
//! Two accounts share a community with a voice channel. The second joins its call first from a
//! call engine of its own, speaking a tone; the first, in the app, sees them listed under the
//! channel and speaking, joins by pressing the channel, and the two must hear each other's tones
//! (each side's played level, measured rather than played), see each other, mute and deafen, and
//! set the other's volume and mute them for themself; then the first leaves. The app's calls
//! speak a tone too (`CallAudio`), so the machine's microphone is never opened. The deployment
//! must allow registration without an invite. A development build only, since the address is
//! plain HTTP at this machine, and one with WebRTC.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use aspen_client_webrtc::{Audio, PlayedLevel};
use aspen_gpui::calls::engine::CallEngine;
use aspen_gpui::calls::live::CallAudio;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::drive::{click_label, linger, save, settle, sign_in};
use voice_client::sounds::SoundCue;
use voice_client::state::{CallObserver, CallState, CallStatus};

/// A played level at or above this is the other side's tone; silence measures 0.
const HEARD: f64 = 0.05;
/// The most a silenced side may play.
const QUIET: f64 = 0.01;
/// How long a side silenced at its sender is let play what was already on its way, and what the
/// receiver's loss concealment makes of the gap, before it is listened to.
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

/// The second account's engine's latest snapshot.
#[derive(Default)]
struct Latest(Mutex<CallState>);

impl CallObserver for Latest {
    fn state_changed(&self, state: &CallState) {
        *self.0.lock().unwrap() = state.clone();
    }

    fn play_sound(&self, _cue: SoundCue) {}
}

/// Right-clicks the element labelled `label` in the sidebar.
fn right_click_in_sidebar(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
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

/// The sidebar, where the people in a call are listed under its channel. A person's name and
/// marks show on the call's screen too, and their name in the conversation's join notices.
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

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let screens = PathBuf::from(args.next().expect("a directory for the screens"));
    std::fs::create_dir_all(&screens).unwrap();
    let io = Io::new().unwrap();
    let (first, second) = (
        support::register(&io, &origin),
        support::register(&io, &origin),
    );
    let channel = support::voice_community(&io, &origin, &first, &second);

    let mut cx = support::drive::app();
    let app_heard = Arc::new(Loudest::default());
    cx.update(|cx| {
        cx.set_global(CallAudio(Audio::Tone {
            hz: 440.,
            played: app_heard.sink(),
        }))
    });
    let window = sign_in(&mut cx, &io, &origin, &first);
    shows(&mut cx, window, "Lounge");
    save(&mut cx, window, &screens, "01-voice-channel");

    // The second account joins first, from an engine of its own, speaking a tone.
    let other = support::signed_in(&io, &origin, &second);
    let other_heard = Arc::new(Loudest::default());
    let other_state = Arc::new(Latest::default());
    let (other_engine, answering) = CallEngine::start(
        &io,
        &other,
        Audio::Tone {
            hz: 660.,
            played: other_heard.sink(),
        },
        other_state.clone(),
    )
    .expect("the second account's call engine starts");
    cx.update(|cx| cx.foreground_executor().spawn(answering).detach());
    other_engine.join(channel);
    sidebar_shows(&mut cx, window, &tr::profile::show(&second));
    // A tone that speaks from the moment its owner joins makes no `voiceSpeaking` event the
    // stream carries, and a steady one never pauses to make another; a mute and unmute start its
    // levels over, which does.
    settle(&mut cx, window, |_| {
        other_state.0.lock().unwrap().status == CallStatus::Connected
    });
    other_engine.engine().set_muted(true);
    settle(&mut cx, window, |_| other_state.0.lock().unwrap().muted);
    other_engine.engine().set_muted(false);
    sidebar_shows(&mut cx, window, &tr::voice::speaking(&second));
    save(&mut cx, window, &screens, "02-someone-speaking");

    // Pressing the channel joins its call and shows its screen.
    click_label(&mut cx, window, "Lounge");
    shows(&mut cx, window, &tr::voice::connected());
    shows(&mut cx, window, &tr::voice::leave_call_button());
    settle(&mut cx, window, |_| {
        app_heard.get() >= HEARD && other_heard.get() >= HEARD
    });
    println!(
        "the app played the other's tone at {:.3}, the other played the app's at {:.3}",
        app_heard.get(),
        other_heard.get()
    );
    sidebar_shows(&mut cx, window, &tr::voice::speaking(&first));
    {
        let seen = other_state.0.lock().unwrap();
        assert_eq!(seen.status, CallStatus::Connected);
        assert_eq!(seen.participants.len(), 1, "the other sees the app's user");
    }
    save(&mut cx, window, &screens, "03-in-the-call");

    // Muting shows at once, and the server's word reaches the list.
    click_label(&mut cx, window, &tr::voice::mute());
    shows(&mut cx, window, &tr::voice::unmute());
    sidebar_shows(&mut cx, window, &tr::voice::muted_mark());
    settle(&mut cx, window, |_| {
        other_state.0.lock().unwrap().participants[0].muted
    });
    linger(&mut cx, window, DRAIN);
    other_heard.reset();
    linger(&mut cx, window, SILENCE);
    assert!(
        other_heard.get() < QUIET,
        "the app's user is heard at {:.3} muted",
        other_heard.get()
    );
    click_label(&mut cx, window, &tr::voice::deafen());
    shows(&mut cx, window, &tr::voice::undeafen());
    sidebar_shows(&mut cx, window, &tr::voice::deafened_mark());
    save(&mut cx, window, &screens, "04-muted-and-deafened");
    click_label(&mut cx, window, &tr::voice::undeafen());
    shows(&mut cx, window, &tr::voice::deafen());
    click_label(&mut cx, window, &tr::voice::unmute());
    shows(&mut cx, window, &tr::voice::mute());
    sidebar_gone(&mut cx, window, &tr::voice::muted_mark());
    // Each still speaks to the server while hearing the other.
    sidebar_shows(&mut cx, window, &tr::voice::speaking(&first));
    sidebar_shows(&mut cx, window, &tr::voice::speaking(&second));

    // The other's menu: their volume, and muting them for this user alone.
    right_click_in_sidebar(&mut cx, window, &tr::profile::show(&second));
    shows(&mut cx, window, &tr::voice::mute_for_me());
    save(&mut cx, window, &screens, "05-participant-menu");
    click_label(&mut cx, window, &tr::voice::mute_for_me());
    sidebar_shows(&mut cx, window, &tr::voice::muted_for_you_mark());
    save(&mut cx, window, &screens, "06-muted-for-me");
    // Muted for this user, the other plays at nothing here, and again once unmuted.
    app_heard.reset();
    linger(&mut cx, window, SILENCE);
    assert!(
        app_heard.get() < QUIET,
        "the other still plays at {:.3} muted for this user",
        app_heard.get()
    );
    right_click_in_sidebar(&mut cx, window, &tr::profile::show(&second));
    click_label(&mut cx, window, &tr::voice::unmute_for_me());
    sidebar_gone(&mut cx, window, &tr::voice::muted_for_you_mark());
    settle(&mut cx, window, |_| app_heard.get() >= HEARD);

    // Leaving takes the call bar away and the user out of the list.
    click_label(&mut cx, window, &tr::voice::leave());
    gone(&mut cx, window, &tr::voice::call_bar_label());
    sidebar_gone(&mut cx, window, &tr::profile::show(&first));
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &screens, "07-left");
    settle(&mut cx, window, |_| {
        other_state.0.lock().unwrap().participants.is_empty()
    });
    other_engine.leave();
    drop(other_engine);
    println!("calls driver passed");
}
