//! Drives a DM's calls and their rings headlessly against a running deployment and its voice
//! server, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example dm_calls -- http://127.0.0.1:19540 <directory>`.
//! Two accounts share a community and a DM: the app's user, and a caller who acts from a call engine of their
//! own, speaking a tone. The caller rings the app, which must open the incoming call with its
//! ringtone and mark the DM's row; Escape declines it, which must stop the ringtone and not ring
//! again. The caller rings again and the app lets it run out, after which the dialog must close
//! and the ringtone stop by themselves. The third ring the app accepts, which must open the DM
//! with its call above the messages and join it, the caller heard. Then the app starts a call
//! from the DM's header, which must show the caller as rung and play the dial tone until the
//! caller joins. The app's call speaks a tone (`CallAudio`), and its sounds are measured rather
//! than played, so the machine's microphone and speakers are never opened. The deployment must
//! allow registration without an invite. A development build only, since the address is plain
//! HTTP at this machine, and one with WebRTC.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_client_webrtc::{Audio, CameraChoice, PlayedLevel, ScreenChoice};
use aspen_gpui::calls::engine::CallEngine;
use aspen_gpui::calls::live::{CallAudio, CallCamera, CallScreen};
use aspen_wire::{ChannelId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support::drive::{click, click_label, linger, press, save, settle, sign_in};
use voice_client::sounds::SoundCue;
use voice_client::state::{CallObserver, CallState, CallStatus};

/// A played level at or above this is the other side's tone; silence measures 0.
const HEARD: f64 = 0.05;
/// The ringtone or the dial tone measures at least this while it plays: the dial tone, the
/// quieter, at about 0.05 at its loudest, the ringtone at about 0.07.
const SOUNDING: f64 = 0.03;
/// The most a side may play while nothing should sound.
const QUIET: f64 = 0.01;
/// How long a sound stopped is let play what was already on its way before it is listened to.
const DRAIN: Duration = Duration::from_millis(1000);
/// How long a side is listened to for silence.
const SILENCE: Duration = Duration::from_millis(1500);
/// Longer than the dial tone's recording, so a loop of it is heard however its quiet parts fall.
const A_LOOP: Duration = Duration::from_millis(4500);
/// Longer than the server rings for (`RING_SECONDS`).
const RING_RUNS_OUT: Duration = Duration::from_secs(40);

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

/// The caller's engine's latest snapshot.
#[derive(Default)]
struct Latest(Mutex<CallState>);

impl Latest {
    fn status(&self) -> CallStatus {
        self.0.lock().unwrap().status
    }
}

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

/// Waits until the element `id` is drawn, or is not.
fn drawn(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: &str, wanted: bool) {
    settle(cx, window, |window| {
        window
            .try_find(ElementId::Name(id.to_owned().into()))
            .is_some()
            == wanted
    });
}

/// The rail's entry for the DMs, named "Direct messages" and then what is unread in them.
fn open_dms(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    settle(cx, window, |window| {
        window.find_all_by_role(Role::Link).into_iter().any(|link| {
            link.label()
                .is_some_and(|label| label.starts_with(&tr::dms::label()))
        })
    });
    cx.update_window(window, |_, window, cx| {
        let entry = window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|link| {
                link.label()
                    .is_some_and(|label| label.starts_with(&tr::dms::label()))
            })
            .expect("the rail's DMs entry");
        click(window, &entry, cx);
    })
    .unwrap();
    shows(cx, window, &tr::dms::new_message());
}

/// Waits for the caller's engine to reach `status`.
fn caller_reaches(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    caller: &Latest,
    status: CallStatus,
) {
    settle(cx, window, |_| caller.status() == status);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let screens = PathBuf::from(args.next().expect("a directory for the screens"));
    std::fs::create_dir_all(&screens).unwrap();
    let io = Io::new().unwrap();
    let names = [(); 2].map(|()| support::register(&io, &origin));
    let [app_name, caller_name] = &names;
    let app_rest = support::signed_in(&io, &origin, app_name);
    let caller = support::signed_in(&io, &origin, caller_name);
    // People message only those they share a community with.
    let community = block_on(caller.call(operations::create_community(&request(json!({
        "name": format!("DM calls {}", fastrand::u16(..)),
    })))))
    .expect("making a community")
    .id;
    let invite = block_on(caller.call(operations::create_invite(&community, &request(json!({})))))
        .expect("inviting");
    block_on(app_rest.call(operations::join_community(
        &community,
        &request(json!({ "inviteCode": invite.code })),
    )))
    .expect("joining");
    let dm: ChannelId = block_on(caller.call(operations::open_dm(&request(json!({
        "recipients": [me(&app_rest)],
    })))))
    .expect("opening the DM")
    .id;
    let caller_id = me(&caller);

    let mut cx = support::drive::app();
    let app_heard = Arc::new(Loudest::default());
    let app_sounds = Arc::new(Loudest::default());
    cx.update(|cx| {
        cx.set_global(CallAudio(Audio::Tone {
            hz: 440.,
            played: app_heard.sink(),
            cues: app_sounds.sink(),
        }));
        cx.set_global(CallCamera(CameraChoice::Pattern));
        cx.set_global(CallScreen(ScreenChoice::Pattern));
    });
    let window = sign_in(&mut cx, &io, &origin, app_name);
    open_dms(&mut cx, window);
    shows(&mut cx, window, caller_name);

    let caller_state = Arc::new(Latest::default());
    let (caller_engine, answering) = CallEngine::start(
        &io,
        &caller,
        Audio::Tone {
            hz: 660.,
            played: Arc::new(|_| {}),
            cues: Arc::new(|_| {}),
        },
        caller_state.clone(),
    )
    .expect("the caller's call engine starts");
    cx.update(|cx| cx.foreground_executor().spawn(answering).detach());

    // The caller rings the app: the incoming call opens with the ringtone, and the DM's row is
    // marked. Escape declines, which stops the ringtone, and the ring does not open again.
    caller_engine.join(dm);
    caller_reaches(&mut cx, window, &caller_state, CallStatus::Connected);
    shows(&mut cx, window, &tr::voice::incoming_call(caller_name));
    shows(&mut cx, window, &tr::voice::call_under_way());
    settle(&mut cx, window, |_| app_sounds.get() >= SOUNDING);
    println!("the ringtone played at {:.3}", app_sounds.get());
    save(&mut cx, window, &screens, "01-incoming");
    press(&mut cx, window, "escape");
    gone(&mut cx, window, &tr::voice::incoming_call(caller_name));
    linger(&mut cx, window, DRAIN);
    app_sounds.reset();
    linger(&mut cx, window, SILENCE);
    assert!(
        app_sounds.get() < QUIET,
        "the ringtone still plays at {:.3} once declined",
        app_sounds.get()
    );
    gone(&mut cx, window, &tr::voice::incoming_call(caller_name));
    caller_engine.leave();
    caller_reaches(&mut cx, window, &caller_state, CallStatus::Idle);
    gone(&mut cx, window, &tr::voice::call_under_way());

    // A ring left unanswered runs out: its dialog closes and its ringtone stops by themselves.
    caller_engine.join(dm);
    shows(&mut cx, window, &tr::voice::incoming_call(caller_name));
    let rang = Instant::now();
    // The app wakes for the ring's end on the executor's clock, which stands still here unless
    // moved, so it is moved with real time, which the deployment's clock keeps.
    let mut moved = Instant::now();
    loop {
        let now = Instant::now();
        cx.advance_clock(now - moved);
        moved = now;
        let ringing = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window
                    .try_find_by_label(&tr::voice::incoming_call(caller_name))
                    .is_some()
            })
            .unwrap();
        if !ringing {
            break;
        }
        assert!(rang.elapsed() < RING_RUNS_OUT, "the ring did not run out");
        linger(&mut cx, window, Duration::from_millis(100));
    }
    println!(
        "the ring ran out after {:.1} s",
        rang.elapsed().as_secs_f64()
    );
    linger(&mut cx, window, DRAIN);
    app_sounds.reset();
    linger(&mut cx, window, SILENCE);
    assert!(
        app_sounds.get() < QUIET,
        "the ringtone still plays at {:.3} once the ring ran out",
        app_sounds.get()
    );
    caller_engine.leave();
    caller_reaches(&mut cx, window, &caller_state, CallStatus::Idle);
    gone(&mut cx, window, &tr::voice::call_under_way());

    // Accepting opens the DM, with its call above the messages, and joins it.
    caller_engine.join(dm);
    shows(&mut cx, window, &tr::voice::incoming_call(caller_name));
    click_label(&mut cx, window, &tr::voice::accept());
    gone(&mut cx, window, &tr::voice::incoming_call(caller_name));
    shows(&mut cx, window, &tr::voice::connected());
    shows(&mut cx, window, &tr::voice::dm_call_label());
    app_heard.reset();
    settle(&mut cx, window, |_| app_heard.get() >= HEARD);
    // In the call, the header offers no call to start or join.
    gone(&mut cx, window, &tr::voice::start_call());
    save(&mut cx, window, &screens, "02-accepted");
    click_label(&mut cx, window, &tr::voice::leave());
    gone(&mut cx, window, &tr::voice::call_bar_label());
    caller_engine.leave();
    caller_reaches(&mut cx, window, &caller_state, CallStatus::Idle);
    gone(&mut cx, window, &tr::voice::dm_call_label());

    // The app starts a call from the DM's header: the caller shows as rung, and the dial tone
    // plays under the call until they join.
    click_label(&mut cx, window, &tr::voice::start_call());
    shows(&mut cx, window, &tr::voice::connected());
    let rung = format!("voice-ringing-{}", caller_id.0);
    drawn(&mut cx, window, &rung, true);
    // Past the sound of joining, what plays is the dial tone.
    linger(&mut cx, window, DRAIN * 2);
    app_sounds.reset();
    linger(&mut cx, window, A_LOOP);
    assert!(
        app_sounds.get() >= SOUNDING,
        "the dial tone plays at {:.3}",
        app_sounds.get()
    );
    println!("the dial tone played at {:.3}", app_sounds.get());
    save(&mut cx, window, &screens, "03-ringing-them");
    caller_engine.join(dm);
    caller_reaches(&mut cx, window, &caller_state, CallStatus::Connected);
    drawn(&mut cx, window, &rung, false);
    // Past the sound of their joining, nothing plays.
    linger(&mut cx, window, DRAIN * 2);
    app_sounds.reset();
    linger(&mut cx, window, A_LOOP);
    assert!(
        app_sounds.get() < QUIET,
        "the dial tone still plays at {:.3} once they joined",
        app_sounds.get()
    );
    save(&mut cx, window, &screens, "04-both-in");
    click_label(&mut cx, window, &tr::voice::leave());
    gone(&mut cx, window, &tr::voice::call_bar_label());
    caller_engine.leave();
    println!("DM calls driver passed");
}
