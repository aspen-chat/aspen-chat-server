//! Proves sound crosses a call on the desktop's call engine, headlessly: two accounts join a
//! voice channel's call on the deployment's voice server, each with WebRTC's test audio for a
//! microphone (a tone) and speakers (measured, not played), and each must play the other's tone
//! and see the other in the call, speaking. Then both leave.
//! `cargo run -p aspen_gpui --example call_audio -- http://127.0.0.1:19540`. Registers two
//! accounts, so the deployment must allow registration without an invite. A development build
//! only, since the address is plain HTTP at this machine, and one with WebRTC
//! (`scripts/webrtc_build.py build --platform linux`).

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_io::Io;
use aspen_client_webrtc::Audio;
use aspen_gpui::calls::engine::CallEngine;
use futures::executor::LocalPool;
use futures::task::LocalSpawnExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use voice_client::sounds::SoundCue;
use voice_client::state::{CallObserver, CallState, CallStatus};

/// A played level at or above this is the other side's tone; silence measures 0.
const HEARD: f64 = 0.05;
const LIMIT: Duration = Duration::from_secs(30);

/// One side of the call: its engine's latest snapshot and the loudest it has played.
#[derive(Default)]
struct Side {
    state: Mutex<CallState>,
    loudest: Mutex<f64>,
}

impl CallObserver for Side {
    fn state_changed(&self, state: &CallState) {
        *self.state.lock().unwrap() = state.clone();
    }

    fn play_sound(&self, _cue: SoundCue) {}
}

fn start(io: &Io, origin: &str, name: &str, hz: f64, pool: &LocalPool) -> (CallEngine, Arc<Side>) {
    let client = support::signed_in(io, origin, name);
    let side = Arc::new(Side::default());
    let played = Arc::clone(&side);
    let (engine, answering) = CallEngine::start(
        io,
        &client,
        Audio::Tone {
            hz,
            played: Arc::new(move |level| {
                let mut loudest = played.loudest.lock().unwrap();
                *loudest = loudest.max(level);
            }),
            cues: Arc::new(|_| {}),
        },
        side.clone(),
    )
    .expect("the call engine starts");
    pool.spawner().spawn_local(answering).unwrap();
    (engine, side)
}

/// Runs the pool, which answers the engines' asks for tokens, until `done` holds or the limit
/// passes, which fails the check with `waiting_for`.
fn wait(pool: &mut LocalPool, waiting_for: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < LIMIT,
            "timed out after {LIMIT:?} waiting for {waiting_for}"
        );
        pool.run_until_stalled();
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn main() {
    let origin = std::env::args()
        .nth(1)
        .expect("the deployment's origin, as http://127.0.0.1:19540");
    let io = Io::new().unwrap();
    let (first, second) = (
        support::register(&io, &origin),
        support::register(&io, &origin),
    );
    let channel = support::voice_community(&io, &origin, &first, &second);
    let mut pool = LocalPool::new();
    let (a, side_a) = start(&io, &origin, &first, 440.0, &pool);
    let (b, side_b) = start(&io, &origin, &second, 660.0, &pool);
    a.join(channel);
    b.join(channel);
    let sides = [("first", &side_a), ("second", &side_b)];
    wait(&mut pool, "both to be connected", || {
        sides.iter().all(|(name, side)| {
            let state = side.state.lock().unwrap();
            if state.status == CallStatus::Failed {
                panic!(
                    "the {name} side's call failed: {:?} {:?}",
                    state.error_kind, state.error
                );
            }
            state.status == CallStatus::Connected
        })
    });
    println!("both connected");
    wait(&mut pool, "each to play the other's tone", || {
        sides
            .iter()
            .all(|(_, side)| *side.loudest.lock().unwrap() >= HEARD)
    });
    for (name, side) in sides {
        println!(
            "the {name} side played the other's tone at {:.3}",
            *side.loudest.lock().unwrap()
        );
    }
    wait(&mut pool, "each to see the other speaking", || {
        sides.iter().all(|(_, side)| {
            let state = side.state.lock().unwrap();
            state.participants.len() == 1 && state.participants[0].speaking
        })
    });
    println!("each sees the other in the call, speaking");
    a.leave();
    b.leave();
    wait(&mut pool, "both to have left", || {
        sides
            .iter()
            .all(|(_, side)| side.state.lock().unwrap().status == CallStatus::Idle)
    });
    println!("call audio check passed");
    drop((a, b));
    pool.run_until_stalled();
}
