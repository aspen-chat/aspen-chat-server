//! Scenarios of the call against scripted voice servers, the API server, and a peer connection
//! that records what it is asked, on a paused clock.

mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use support::*;
use uuid::Uuid;
use voice_client::call::{
    CONNECT_TIMEOUT, Command, ICE_RECOVERY_LIMIT, ICE_RESTART_INTERVAL, PING_TIMEOUT, RANKING_KEPT,
    READY_TIMEOUT, RESUME_DELAY_MAX, RESUME_GRACE,
};
use voice_client::outside::{CaptureOffer, Outside, OutsideSender};
use voice_client::peer_connection::{ConnectionState, Direction, PeerConnectionKind, TrackId};
use voice_client::state::{CallState, CallStatus, EndedReason, ErrorKind, SessionEndReason};
use voice_protocol::signal::Grants;
use voice_protocol::signal::{
    ClientMessage, ConnectionKind, KickReason, MediaSource, Section, ServerMessage, SlotAssignment,
    SourceInfo, VideoCodec, WatchedVideo,
};

const A: &str = "https://a.example.org";
const B: &str = "https://b.example.org";
const C: &str = "https://c.example.org";

/// The pause a `World::new(0.5)` takes before a rejoin or a resume retry.
const PAUSE: Duration = Duration::from_millis(500);

/// What a `World::new(0.5)` waits before asking again after a rejoin could not reach the
/// server it named, of an offer that does not say `offerSilenceSeconds`: the default, and an
/// eighth more, half the most jitter.
const SILENCE: Duration = Duration::from_millis(67_500);

fn mic() -> TrackId {
    World::microphone()
}

fn error(detail: &str, fatal: bool, retry: Option<u64>, refused: Option<&str>) -> ServerMessage {
    ServerMessage::Error {
        detail: detail.to_string(),
        fatal,
        retry_after_seconds: retry,
        refused: refused.map(str::to_string),
        source: None,
    }
}

/// A refused `send` naming the source it asked for, as a voice server that names it sends.
fn send_refused(source: MediaSource, detail: &str, retry: Option<u64>) -> ServerMessage {
    ServerMessage::Error {
        detail: detail.to_string(),
        fatal: false,
        retry_after_seconds: retry,
        refused: Some("send".to_string()),
        source: Some(source),
    }
}

// --- Joining --------------------------------------------------------------------------------

#[test]
fn the_timeouts_are_as_documented() {
    assert_eq!(READY_TIMEOUT, Duration::from_secs(6));
    assert_eq!(PING_TIMEOUT, Duration::from_secs(3));
    assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(15));
    assert_eq!(voice_client::call::REJOIN_DELAY_MAX, Duration::from_secs(1));
    assert_eq!(RESUME_DELAY_MAX, Duration::from_secs(1));
    assert_eq!(RESUME_GRACE, Duration::from_secs(20));
    assert_eq!(ICE_RESTART_INTERVAL, Duration::from_secs(4));
    assert_eq!(ICE_RECOVERY_LIMIT, Duration::from_secs(30));
}

#[tokio::test(start_paused = true)]
async fn candidates_are_tried_nearest_first_and_one_that_refuses_is_reported() {
    let w = World::new(0.5);
    w.http.health.lock().unwrap().extend([
        (A.to_string(), Health::After(Duration::from_millis(50))),
        (B.to_string(), Health::After(Duration::from_millis(10))),
        (C.to_string(), Health::Silent),
    ]);
    let (a, b, c) = (
        w.sockets.server(A),
        w.sockets.server(B),
        w.sockets.server(C),
    );
    b.set(Behaviour::Refuse);
    let offer = Offer::to(w.channel, &[A, B, C]);
    w.join(&offer).await;
    assert_eq!(w.state().status, CallStatus::Joining);
    assert_eq!(w.http.health_asked().len(), 3);
    assert!(
        w.sockets.connected.lock().unwrap().is_empty(),
        "ranking first"
    );
    advance(Duration::from_millis(10)).await;
    advance(Duration::from_millis(40)).await;
    assert!(
        w.sockets.connected.lock().unwrap().is_empty(),
        "the silent one is waited for"
    );
    advance(PING_TIMEOUT - Duration::from_millis(50)).await;
    assert_eq!(
        *w.sockets.connected.lock().unwrap(),
        vec!["wss://b.example.org/ws", "wss://a.example.org/ws"]
    );
    assert_eq!(w.http.failures_reported(), vec![offer.candidates[1].0]);
    w.admit(&a).await;
    assert_eq!(c.connections(), 0);
    assert_eq!(w.sockets.connected.lock().unwrap().len(), 2);
    let state = w.state();
    assert_eq!(state.session, Some(w.session));
    assert_eq!(state.user, Some(w.user));
    assert_eq!(state.audio_slots, 16);
    assert_eq!(state.slots[0].track, Some(w.pcs.latest().received("0")));
    assert_eq!(state.microphone, Some(mic()));
    assert_eq!(
        state.grants,
        Grants {
            speak: true,
            share_screen: true,
            camera: true,
            transfer_files: true
        }
    );
}

#[tokio::test(start_paused = true)]
async fn one_candidate_is_tried_without_ranking() {
    let w = World::new(0.5);
    let (_, _) = w.connected(A).await;
    assert!(w.http.health_asked().is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_same_servers_offered_within_the_ranking_kept_are_tried_in_its_order_unpinged() {
    let w = World::new(0.5);
    w.http.health.lock().unwrap().extend([
        (A.to_string(), Health::After(Duration::from_millis(50))),
        (B.to_string(), Health::After(Duration::from_millis(10))),
    ]);
    let b = w.sockets.server(B);
    let mut offer = Offer::to(w.channel, &[A, B]);
    let joined = |w: &World| w.sockets.connected.lock().unwrap().clone();
    w.join(&offer).await;
    advance(Duration::from_millis(10)).await;
    advance(Duration::from_millis(40)).await;
    assert_eq!(joined(&w), ["wss://b.example.org/ws"]);
    w.admit(&b).await;
    w.send(Command::Leave);
    settle().await;
    // The same servers, offered the other way round.
    offer.candidates.reverse();
    advance(RANKING_KEPT - Duration::from_millis(1)).await;
    w.join(&offer).await;
    assert_eq!(w.http.health_asked().len(), 2, "no pings");
    assert_eq!(joined(&w).last().unwrap(), "wss://b.example.org/ws");
    w.admit(&b).await;
    w.send(Command::Leave);
    settle().await;
    advance(Duration::from_millis(1)).await;
    w.join(&offer).await;
    assert_eq!(
        w.http.health_asked().len(),
        4,
        "pinged again once it is older"
    );
}

#[tokio::test(start_paused = true)]
async fn a_ranking_no_server_answered_is_not_kept() {
    let w = World::new(0.5);
    w.http.health.lock().unwrap().extend([
        (A.to_string(), Health::Silent),
        (B.to_string(), Health::Silent),
    ]);
    let a = w.sockets.server(A);
    let offer = Offer::to(w.channel, &[A, B]);
    w.join(&offer).await;
    advance(PING_TIMEOUT).await;
    w.admit(&a).await;
    w.send(Command::Leave);
    settle().await;
    w.join(&offer).await;
    assert_eq!(w.http.health_asked().len(), 4);
}

#[tokio::test(start_paused = true)]
async fn a_server_that_does_not_answer_ready_in_time_is_reported_and_the_next_tried() {
    let w = World::new(0.5);
    w.http
        .health
        .lock()
        .unwrap()
        .insert(B.to_string(), Health::After(Duration::from_millis(5)));
    let (a, b) = (w.sockets.server(A), w.sockets.server(B));
    let offer = Offer::to(w.channel, &[A, B]);
    w.join(&offer).await;
    advance(PING_TIMEOUT).await;
    assert_eq!(a.connections(), 1);
    assert!(a.received().contains(&ClientMessage::Identify {
        token: "join-token".to_string()
    }));
    advance(READY_TIMEOUT - Duration::from_millis(1)).await;
    assert_eq!(b.connections(), 0);
    advance(Duration::from_millis(1)).await;
    assert!(a.is_closed());
    assert_eq!(w.http.failures_reported(), vec![offer.candidates[0].0]);
    assert_eq!(b.connections(), 1);
    w.admit(&b).await;
    // Nothing of the first candidate's late answer reaches the call.
    assert_eq!(w.state().status, CallStatus::Connected);
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_hangs_is_the_servers_failure_too() {
    let w = World::new(0.5);
    let (a, b) = (w.sockets.server(A), w.sockets.server(B));
    a.set(Behaviour::Hang);
    let offer = Offer::to(w.channel, &[A, B]);
    w.join(&offer).await;
    advance(PING_TIMEOUT + READY_TIMEOUT).await;
    assert_eq!(w.http.failures_reported(), vec![offer.candidates[0].0]);
    w.admit(&b).await;
}

#[tokio::test(start_paused = true)]
async fn media_that_never_connects_times_out_and_the_next_candidate_is_tried() {
    let w = World::new(0.5);
    let (a, b) = (w.sockets.server(A), w.sockets.server(B));
    let offer = Offer::to(w.channel, &[A, B]);
    w.join(&offer).await;
    advance(PING_TIMEOUT).await;
    a.received();
    a.ready(w.session, w.user, Vec::new(), "secret");
    settle().await;
    a.offer(1, vec![slot("0", 0)]);
    settle().await;
    assert!(matches!(
        a.received().as_slice(),
        [
            ClientMessage::Send {
                source: MediaSource::Microphone,
                external: false
            },
            ClientMessage::Answer { revision: 1, .. }
        ]
    ));
    assert_eq!(w.state().status, CallStatus::Joining);
    w.pcs.latest().report(ConnectionState::Disconnected);
    settle().await;
    assert!(
        a.received().is_empty(),
        "no ICE restart is asked for while joining"
    );
    advance(CONNECT_TIMEOUT).await;
    assert_eq!(a.received(), vec![ClientMessage::Leave]);
    assert!(a.is_closed());
    assert!(w.pcs.latest().is_closed());
    assert_eq!(w.http.failures_reported(), vec![offer.candidates[0].0]);
    assert_eq!(w.state().session, None);
    w.admit(&b).await;
    assert_eq!(w.pcs.count(), 2);
    assert_eq!(w.state().microphone, Some(mic()));
}

#[tokio::test(start_paused = true)]
async fn media_that_fails_while_joining_tries_the_next_candidate() {
    let w = World::new(0.5);
    let (a, b) = (w.sockets.server(A), w.sockets.server(B));
    let offer = Offer::to(w.channel, &[A, B]);
    w.join(&offer).await;
    advance(PING_TIMEOUT).await;
    a.ready(w.session, w.user, Vec::new(), "secret");
    settle().await;
    a.offer(1, vec![slot("0", 0)]);
    settle().await;
    w.pcs.latest().report(ConnectionState::Failed);
    settle().await;
    assert_eq!(w.http.failures_reported(), vec![offer.candidates[0].0]);
    w.admit(&b).await;
}

#[tokio::test(start_paused = true)]
async fn a_refusal_for_coming_too_fast_fails_the_join_and_blames_no_server() {
    let w = World::new(0.5);
    let (a, b) = (w.sockets.server(A), w.sockets.server(B));
    let offer = Offer::to(w.channel, &[A, B]);
    w.join(&offer).await;
    advance(PING_TIMEOUT).await;
    a.send(&error("too many identify frames", true, Some(30), None));
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Failed);
    assert_eq!(state.error_kind, Some(ErrorKind::Refused));
    assert_eq!(state.retry_after_seconds, Some(30));
    assert_eq!(state.error.as_deref(), Some("too many identify frames"));
    assert_eq!(state.channel, Some(w.channel));
    assert_eq!(
        state.microphone, None,
        "a failed call releases the microphone"
    );
    assert!(w.http.failures_reported().is_empty());
    assert_eq!(b.connections(), 0);
    assert!(a.is_closed());
}

#[tokio::test(start_paused = true)]
async fn a_fatal_error_without_a_wait_is_the_servers_failure() {
    let w = World::new(0.5);
    let (a, b) = (w.sockets.server(A), w.sockets.server(B));
    let offer = Offer::to(w.channel, &[A, B]);
    w.join(&offer).await;
    advance(PING_TIMEOUT).await;
    a.send(&error("the token is not for this server", true, None, None));
    settle().await;
    assert_eq!(w.http.failures_reported(), vec![offer.candidates[0].0]);
    w.admit(&b).await;
}

#[tokio::test(start_paused = true)]
async fn every_candidate_failing_fails_the_call_with_the_last_reason() {
    let w = World::new(0.5);
    let (a, b) = (w.sockets.server(A), w.sockets.server(B));
    a.set(Behaviour::Refuse);
    let offer = Offer::to(w.channel, &[A, B]);
    w.join(&offer).await;
    advance(PING_TIMEOUT).await;
    b.send(&error("the token expired", true, None, None));
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Failed);
    assert_eq!(state.error_kind, Some(ErrorKind::Server));
    assert_eq!(state.error.as_deref(), Some("the token expired"));
    assert_eq!(
        w.http.failures_reported(),
        vec![offer.candidates[0].0, offer.candidates[1].0]
    );
}

#[tokio::test(start_paused = true)]
async fn a_join_offer_the_api_server_refuses_fails_at_once() {
    let w = World::new(0.5);
    w.http
        .answer_join(problem(403, "blocked", "A block stands between you."));
    w.send(Command::SetMicrophone(Some(mic())));
    w.send(Command::Join { channel: w.channel });
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Failed);
    assert_eq!(state.error_kind, Some(ErrorKind::Offer));
    assert_eq!(state.error.as_deref(), Some("A block stands between you."));
    assert!(w.sockets.connected.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_speaking_join_without_a_microphone_fails_before_any_server() {
    let w = World::new(0.5);
    w.http.answer_join(Offer::to(w.channel, &[A]).response());
    w.sockets.server(A);
    w.send(Command::Join { channel: w.channel });
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Failed);
    assert_eq!(state.error_kind, Some(ErrorKind::Microphone));
    assert!(w.sockets.connected.lock().unwrap().is_empty());
    assert!(w.http.failures_reported().is_empty());
}

/// A world whose platform opens a microphone when the engine wants one, as a browser does, with a
/// join to `A` waiting for it.
async fn awaiting_a_microphone() -> (World, std::sync::Arc<FakeServer>) {
    let w = World::new(0.5);
    w.snapshots.2.opens.store(true, Ordering::SeqCst);
    let a = w.sockets.server(A);
    w.http.answer_join(Offer::to(w.channel, &[A]).response());
    w.send(Command::Join { channel: w.channel });
    settle().await;
    assert_eq!(w.snapshots.2.asked.load(Ordering::SeqCst), 1);
    assert_eq!(w.state().status, CallStatus::Joining);
    assert!(w.sockets.connected.lock().unwrap().is_empty());
    (w, a)
}

#[tokio::test(start_paused = true)]
async fn a_join_waits_for_a_microphone_being_opened() {
    let (w, a) = awaiting_a_microphone().await;
    w.send(Command::SetMicrophone(Some(mic())));
    settle().await;
    let frames = w.admit(&a).await;
    assert!(frames.contains(&ClientMessage::Send {
        source: MediaSource::Microphone,
        external: false
    }));
    assert_eq!(w.state().microphone, Some(mic()));
}

#[tokio::test(start_paused = true)]
async fn a_join_whose_microphone_could_not_be_opened_fails_before_any_server() {
    let (w, _) = awaiting_a_microphone().await;
    w.send(Command::SetMicrophone(None));
    settle().await;
    assert_eq!(w.state().status, CallStatus::Failed);
    assert_eq!(w.state().error_kind, Some(ErrorKind::Microphone));
    assert!(w.sockets.connected.lock().unwrap().is_empty());
    assert!(w.http.failures_reported().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_join_left_while_its_microphone_opens_is_not_taken_up_again() {
    let (w, _) = awaiting_a_microphone().await;
    w.send(Command::Leave);
    settle().await;
    w.send(Command::SetMicrophone(Some(mic())));
    settle().await;
    assert_eq!(w.state().status, CallStatus::Idle);
    assert!(w.sockets.connected.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_listener_is_asked_for_a_microphone_only_once_they_may_speak() {
    let w = World::new(0.5);
    w.snapshots.2.opens.store(true, Ordering::SeqCst);
    let mut offer = Offer::to(w.channel, &[A]);
    offer.speak = false;
    let a = w.sockets.server(A);
    w.http.answer_join(offer.response());
    w.send(Command::Join { channel: w.channel });
    settle().await;
    w.admit(&a).await;
    assert_eq!(w.snapshots.2.asked.load(Ordering::SeqCst), 0);
    a.send(&ServerMessage::GrantsChanged {
        grants: Grants {
            speak: true,
            share_screen: false,
            camera: false,
            transfer_files: false,
        },
    });
    settle().await;
    assert_eq!(w.snapshots.2.asked.load(Ordering::SeqCst), 1);
    a.received();
    w.send(Command::SetMicrophone(Some(mic())));
    settle().await;
    assert!(a.received().contains(&ClientMessage::Send {
        source: MediaSource::Microphone,
        external: false
    }));
}

#[tokio::test(start_paused = true)]
async fn a_listener_joins_without_a_microphone_and_lets_a_held_one_go() {
    let w = World::new(0.5);
    let mut offer = Offer::to(w.channel, &[A]);
    offer.speak = false;
    let a = w.sockets.server(A);
    w.join(&offer).await;
    assert_eq!(w.state().microphone, None);
    w.admit(&a).await;
    assert!(
        !a.received()
            .iter()
            .any(|f| matches!(f, ClientMessage::Send { .. }))
    );
    assert!(!w.state().grants.speak);
}

#[tokio::test(start_paused = true)]
async fn a_server_not_reached_over_https_is_never_tried_nor_blamed() {
    let w = World::new(0.5);
    let offer = Offer::to(w.channel, &["http://voice.example.org"]);
    w.join(&offer).await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Failed);
    assert_eq!(state.error_kind, Some(ErrorKind::Server));
    assert_eq!(
        state.error.as_deref(),
        Some("http://voice.example.org is not reached over HTTPS")
    );
    assert!(w.sockets.connected.lock().unwrap().is_empty());
    assert!(w.http.failures_reported().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_peer_connection_that_cannot_be_made_is_this_devices_fault() {
    let w = World::new(0.5);
    w.pcs
        .fail_create
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let a = w.sockets.server(A);
    w.join(&Offer::to(w.channel, &[A])).await;
    a.ready(w.session, w.user, Vec::new(), "secret");
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Failed);
    assert_eq!(state.error_kind, Some(ErrorKind::Device));
    assert!(w.http.failures_reported().is_empty());
    assert!(a.received().contains(&ClientMessage::Leave));
    assert!(a.is_closed());
}

#[tokio::test(start_paused = true)]
async fn an_offer_that_cannot_be_applied_while_joining_is_this_devices_fault() {
    let w = World::new(0.5);
    let a = w.sockets.server(A);
    w.join(&Offer::to(w.channel, &[A])).await;
    a.ready(w.session, w.user, Vec::new(), "secret");
    settle().await;
    w.pcs.latest().fail_next_remote();
    a.offer(1, vec![slot("0", 0)]);
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Failed);
    assert_eq!(state.error_kind, Some(ErrorKind::Device));
    assert!(w.http.failures_reported().is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_offer_arriving_while_media_connects_is_answered() {
    let w = World::new(0.5);
    let a = w.sockets.server(A);
    w.join(&Offer::to(w.channel, &[A])).await;
    a.ready(w.session, w.user, Vec::new(), "secret");
    settle().await;
    a.offer(1, vec![slot("0", 0)]);
    settle().await;
    a.send(&ServerMessage::Slots {
        assignments: vec![SlotAssignment {
            slot: 1,
            user: Some(Uuid::now_v7()),
        }],
    });
    a.offer(2, vec![slot("0", 0), slot("1", 1)]);
    settle().await;
    let answers: Vec<u64> = a
        .received()
        .into_iter()
        .filter_map(|f| match f {
            ClientMessage::Answer { revision, .. } => Some(revision),
            _ => None,
        })
        .collect();
    assert_eq!(answers, vec![1, 2]);
    assert_eq!(w.state().status, CallStatus::Joining);
    assert_eq!(w.state().slots.len(), 2);
    w.pcs.latest().report(ConnectionState::Connected);
    settle().await;
    assert_eq!(w.state().status, CallStatus::Connected);
}

#[tokio::test(start_paused = true)]
async fn joining_the_call_already_joined_changes_nothing() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    w.send(Command::Join { channel: w.channel });
    settle().await;
    assert_eq!(w.http.offers_asked(), 1);
    assert_eq!(a.connections(), 1);
    assert_eq!(w.state().status, CallStatus::Connected);
}

#[tokio::test(start_paused = true)]
async fn moving_to_another_call_leaves_the_first_and_keeps_the_microphone() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    w.send(Command::SetWatched(vec![WatchedVideo {
        user: Uuid::now_v7(),
        source: MediaSource::Camera,
    }]));
    settle().await;
    a.received();
    let other = Uuid::now_v7();
    let b = w.sockets.server(B);
    w.http.answer_join(Offer::to(other, &[B]).response());
    w.send(Command::Join { channel: other });
    settle().await;
    assert_eq!(a.received(), vec![ClientMessage::Leave]);
    assert!(a.is_closed());
    assert!(w.pcs.latest().is_closed());
    let state = w.state();
    assert_eq!(state.status, CallStatus::Joining);
    assert_eq!(state.channel, Some(other));
    assert_eq!(state.microphone, Some(mic()));
    assert!(
        state.watching.is_empty(),
        "what was watched belongs to the first call"
    );
    assert!(state.slots.is_empty() && state.participants.is_empty());
    w.admit(&b).await;
    assert!(b.received().is_empty());
    assert_eq!(w.state().microphone, Some(mic()));
}

#[tokio::test(start_paused = true)]
async fn leaving_sends_leave_and_resets_the_state() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    w.send(Command::SetMuted(true));
    settle().await;
    a.received();
    w.send(Command::Leave);
    settle().await;
    assert_eq!(a.received(), vec![ClientMessage::Leave]);
    assert!(a.is_closed());
    assert!(w.pcs.latest().is_closed());
    let state = w.state();
    assert_eq!(state.status, CallStatus::Idle);
    assert_eq!(state.channel, None);
    assert!(!state.muted, "the mute is lifted with the call");
    assert_eq!(state.microphone, None);
    // Leaving again changes nothing, so no snapshot is made of it.
    let snapshots = w.snapshots.0.lock().unwrap().len();
    w.send(Command::Leave);
    settle().await;
    assert_eq!(w.state().status, CallStatus::Idle);
    assert_eq!(w.snapshots.0.lock().unwrap().len(), snapshots);
}

// --- Mute and deafen ------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn the_microphone_is_sent_once_its_section_is_offered_and_muting_takes_it_off_the_sender() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    pc.ops();
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    assert_eq!(
        pc.ops(),
        vec![
            Op::SetRemote("v=0 mids=0,1".to_string()),
            Op::SetDirection("1".to_string(), Direction::SendOnly),
            Op::ReplaceTrack("1".to_string(), Some(mic())),
            Op::CreateAnswer,
            Op::SetLocal(answer_of(&["0", "1"])),
        ]
    );
    assert_eq!(
        a.received(),
        vec![ClientMessage::Answer {
            connection: ConnectionKind::Call,
            revision: 2,
            sdp: answer_of(&["0", "1"])
        }]
    );
    assert_eq!(w.state().sources.len(), 1);
    assert!(!w.state().sources[0].live);
    a.send(&ServerMessage::Sending {
        source: MediaSource::Microphone,
    });
    settle().await;
    assert!(w.state().sources[0].live);

    w.send(Command::SetMuted(true));
    settle().await;
    assert!(w.state().muted, "muting shows at once");
    assert_eq!(
        a.received(),
        vec![ClientMessage::SetState {
            muted: true,
            deafened: false,
            held: false
        }]
    );
    assert_eq!(pc.ops(), vec![Op::ReplaceTrack("1".to_string(), None)]);

    w.send(Command::SetMuted(false));
    settle().await;
    assert!(w.state().muted, "unmuting waits for the server");
    assert_eq!(
        a.received(),
        vec![ClientMessage::SetState {
            muted: false,
            deafened: false,
            held: false
        }]
    );
    assert!(pc.ops().is_empty());
    a.send(&ServerMessage::ParticipantState {
        user: w.user,
        muted: false,
        deafened: false,
        held: false,
    });
    settle().await;
    assert!(!w.state().muted);
    assert_eq!(
        pc.ops(),
        vec![Op::ReplaceTrack("1".to_string(), Some(mic()))]
    );
}

#[tokio::test(start_paused = true)]
async fn the_servers_word_never_shows_the_user_less_silenced_than_they_asked() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    w.send(Command::SetMuted(true));
    w.send(Command::SetDeafened(true));
    settle().await;
    w.pcs.latest().ops();
    // An answer to the earlier, unmuted request.
    a.send(&ServerMessage::ParticipantState {
        user: w.user,
        muted: false,
        deafened: false,
        held: false,
    });
    settle().await;
    let state = w.state();
    assert!(state.muted && state.deafened);
    assert!(w.pcs.latest().ops().is_empty());
    // Someone else's state is theirs.
    let bob = Uuid::now_v7();
    a.send(&ServerMessage::ParticipantJoined {
        user: bob,
        muted: false,
        deafened: false,
    });
    a.send(&ServerMessage::ParticipantState {
        user: bob,
        muted: true,
        deafened: false,
        held: false,
    });
    settle().await;
    assert!(w.state().participants[0].muted);
    assert!(w.state().muted);
}

#[tokio::test(start_paused = true)]
async fn a_moderators_mute_shows_on_the_users_own_controls() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    w.pcs.latest().ops();
    a.send(&ServerMessage::ParticipantState {
        user: w.user,
        muted: true,
        deafened: false,
        held: false,
    });
    settle().await;
    assert!(w.state().muted);
    assert_eq!(
        w.pcs.latest().ops(),
        vec![Op::ReplaceTrack("1".to_string(), None)]
    );
    assert!(!w.state().server_muted);
    w.send(Command::SetServerMuted(true));
    settle().await;
    assert!(w.state().server_muted);
}

#[tokio::test(start_paused = true)]
async fn a_refused_unmute_leaves_the_user_as_shown() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    w.send(Command::SetMuted(true));
    settle().await;
    w.send(Command::SetMuted(false));
    settle().await;
    a.received();
    a.send(&error(
        "too many setState frames",
        false,
        Some(7),
        Some("setState"),
    ));
    settle().await;
    let state = w.state();
    assert!(state.muted);
    let refusal = state.state_refused.clone().expect("the refusal is kept");
    assert_eq!(refusal.retry_after_seconds, Some(7));
    assert_eq!(refusal.detail, "too many setState frames");
    // The next deafen is asked for with the mute as it stands, not the lifted one.
    w.send(Command::SetDeafened(true));
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::SetState {
            muted: true,
            deafened: true,
            held: false
        }]
    );
    assert_eq!(w.state().state_refused, None);
    a.send(&error(
        "too many setState frames",
        false,
        None,
        Some("setState"),
    ));
    settle().await;
    assert!(w.state().state_refused.is_some());
    w.send(Command::ClearStateRefusal);
    settle().await;
    assert_eq!(w.state().state_refused, None);
}

#[tokio::test(start_paused = true)]
async fn deafening_shows_at_once_and_undeafening_waits_for_the_server() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.received();
    w.send(Command::SetDeafened(true));
    settle().await;
    assert!(w.state().deafened);
    w.send(Command::SetDeafened(false));
    settle().await;
    assert!(w.state().deafened);
    assert_eq!(
        a.received(),
        vec![
            ClientMessage::SetState {
                muted: false,
                deafened: true,
                held: false
            },
            ClientMessage::SetState {
                muted: false,
                deafened: false,
                held: false
            }
        ]
    );
    a.send(&ServerMessage::ParticipantState {
        user: w.user,
        muted: false,
        deafened: false,
        held: false,
    });
    settle().await;
    assert!(!w.state().deafened);
}

#[tokio::test(start_paused = true)]
async fn outside_a_call_the_mute_simply_is_the_state() {
    let w = World::new(0.5);
    w.send(Command::SetMuted(true));
    settle().await;
    assert!(w.state().muted);
    w.send(Command::SetMuted(false));
    settle().await;
    assert!(!w.state().muted, "nothing to wait for outside a call");
    w.send(Command::SetMuted(true));
    settle().await;
    let offer = Offer::to(w.channel, &[A]);
    let a = w.sockets.server(A);
    w.join(&offer).await;
    let frames = w.admit(&a).await;
    assert!(frames.contains(&ClientMessage::SetState {
        muted: true,
        deafened: false,
        held: false
    }));
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    assert!(
        w.pcs
            .latest()
            .ops()
            .contains(&Op::ReplaceTrack("1".to_string(), None)),
        "a muted microphone's sender carries nothing from the start"
    );
}

// --- Slots, volume, videos, sources ---------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn slots_grow_with_the_call_and_a_persons_volume_follows_the_slot_they_are_in() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    let (bob, carol) = (Uuid::now_v7(), Uuid::now_v7());
    a.send(&ServerMessage::Slots {
        assignments: vec![SlotAssignment {
            slot: 0,
            user: Some(bob),
        }],
    });
    settle().await;
    assert_eq!(w.state().slots[0].user, Some(bob));
    // A new slot is told of before the offer that adds its section.
    a.send(&ServerMessage::Slots {
        assignments: vec![SlotAssignment {
            slot: 1,
            user: Some(carol),
        }],
    });
    settle().await;
    assert_eq!(w.state().slots.len(), 2);
    assert_eq!(w.state().slots[1].user, Some(carol));
    assert_eq!(w.state().slots[1].track, None);
    pc.ops();
    a.offer(2, vec![slot("0", 0), slot("1", 1)]);
    settle().await;
    assert_eq!(w.state().slots[1].track, Some(pc.received("1")));
    assert!(
        !pc.ops().iter().any(|op| matches!(op, Op::SetVolume(..))),
        "a volume of 1 is not set"
    );

    w.send(Command::SetUserVolume {
        user: carol,
        source: MediaSource::Microphone,
        gain: 2.0,
    });
    settle().await;
    assert_eq!(pc.ops(), vec![Op::SetVolume("1".to_string(), 2.0)]);
    // Carol moves to slot 0, Bob is muted and his slot freed: her volume follows her.
    a.send(&ServerMessage::Slots {
        assignments: vec![
            SlotAssignment {
                slot: 0,
                user: Some(carol),
            },
            SlotAssignment {
                slot: 1,
                user: None,
            },
        ],
    });
    settle().await;
    assert_eq!(pc.ops(), vec![Op::SetVolume("0".to_string(), 2.0)]);
    a.send(&ServerMessage::Slots {
        assignments: vec![SlotAssignment {
            slot: 1,
            user: Some(bob),
        }],
    });
    settle().await;
    assert_eq!(
        pc.ops(),
        vec![Op::SetVolume("1".to_string(), 1.0)],
        "a slot's volume returns to 1 for its next occupant"
    );
    w.send(Command::SetUserMuted {
        user: carol,
        source: MediaSource::Microphone,
        muted: true,
    });
    settle().await;
    assert_eq!(pc.ops(), vec![Op::SetVolume("0".to_string(), 0.0)]);
    w.send(Command::SetUserMuted {
        user: carol,
        source: MediaSource::Microphone,
        muted: false,
    });
    settle().await;
    assert_eq!(pc.ops(), vec![Op::SetVolume("0".to_string(), 2.0)]);
    w.send(Command::SetUserVolume {
        user: carol,
        source: MediaSource::Microphone,
        gain: 40.0,
    });
    settle().await;
    assert_eq!(pc.ops(), vec![Op::SetVolume("0".to_string(), 10.0)]);
}

#[tokio::test(start_paused = true)]
async fn watching_gives_a_section_for_each_video_and_a_shares_sound_has_its_own_volume() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    let bob = Uuid::now_v7();
    w.send(Command::SetUserVolume {
        user: bob,
        source: MediaSource::ScreenAudio,
        gain: 0.5,
    });
    let watched = vec![
        WatchedVideo {
            user: bob,
            source: MediaSource::Screen,
        },
        WatchedVideo {
            user: bob,
            source: MediaSource::Camera,
        },
    ];
    w.send(Command::SetWatched(watched.clone()));
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::Watch {
            video: watched.clone()
        }]
    );
    assert_eq!(w.state().watching, watched);
    pc.ops();
    a.offer(
        2,
        vec![
            slot("0", 0),
            video("1", bob, MediaSource::Screen),
            share_audio("2", bob),
            video("3", bob, MediaSource::Camera),
        ],
    );
    settle().await;
    let state = w.state();
    assert_eq!(state.videos.len(), 2);
    assert_eq!(state.videos[0].source, MediaSource::Screen);
    assert_eq!(state.videos[0].track, pc.received("1"));
    assert_eq!(state.videos[1].track, pc.received("3"));
    assert_eq!(state.share_audio[0].user, bob);
    assert_eq!(state.share_audio[0].track, pc.received("2"));
    let ops = pc.ops();
    assert!(ops.contains(&Op::SetVolume("2".to_string(), 0.5)));
    // The share's sound is answered in stereo, the rest as the platform answered them.
    let stereo = answer_of(&["0", "1", "2", "3"]).replace(
        "a=fmtp:98 minptime=10;useinbandfec=1",
        "a=fmtp:98 minptime=10;useinbandfec=1;stereo=1",
    );
    assert!(ops.contains(&Op::SetLocal(stereo.clone())), "{ops:?}");
    assert!(a.received().contains(&ClientMessage::Answer {
        connection: ConnectionKind::Call,
        revision: 2,
        sdp: stereo,
    }));
    w.send(Command::SetUserMuted {
        user: bob,
        source: MediaSource::ScreenAudio,
        muted: true,
    });
    settle().await;
    assert_eq!(pc.ops(), vec![Op::SetVolume("2".to_string(), 0.0)]);
    // Bob stops sharing: the server takes the sections away.
    a.offer(3, vec![slot("0", 0), video("3", bob, MediaSource::Camera)]);
    settle().await;
    let state = w.state();
    assert_eq!(state.videos.len(), 1);
    assert!(state.share_audio.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_camera_is_sent_with_its_encodings_and_stopped() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    let camera = TrackId("camera-1".to_string());
    w.send(Command::StartSource {
        source: MediaSource::Camera,
        track: camera.clone(),
        external: false,
    });
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::Send {
            source: MediaSource::Camera,
            external: false
        }]
    );
    pc.ops();
    a.offer(
        2,
        vec![
            slot("0", 0),
            sending("1", MediaSource::Microphone),
            sending("2", MediaSource::Camera),
        ],
    );
    settle().await;
    let ops = pc.ops();
    assert!(ops.contains(&Op::ReplaceTrack("2".to_string(), Some(camera.clone()))));
    let (local, encoded) = (
        ops.iter()
            .position(|op| matches!(op, Op::SetLocal(_)))
            .unwrap(),
        ops.iter()
            .position(|op| *op == Op::SetEncoding("2".to_string(), Some(4_000_000), Some(30.0)))
            .expect("the camera's encoding is bounded"),
    );
    assert!(
        local < encoded,
        "bounded once the answer is applied: {ops:?}"
    );
    assert!(
        !ops.iter()
            .any(|op| matches!(op, Op::SetEncoding(mid, ..) if mid == "1"))
    );
    a.send(&ServerMessage::Sending {
        source: MediaSource::Camera,
    });
    settle().await;
    assert!(
        w.state()
            .sources
            .iter()
            .any(|s| s.source == MediaSource::Camera && s.live)
    );
    // Another offer does not set the encodings again.
    a.offer(
        3,
        vec![
            slot("0", 0),
            sending("1", MediaSource::Microphone),
            sending("2", MediaSource::Camera),
            slot("3", 1),
        ],
    );
    settle().await;
    assert!(!pc.ops().iter().any(|op| matches!(op, Op::SetEncoding(..))));
    a.received();
    w.send(Command::StopSource(MediaSource::Camera));
    settle().await;
    assert_eq!(pc.ops(), vec![Op::ReplaceTrack("2".to_string(), None)]);
    assert_eq!(
        a.received(),
        vec![ClientMessage::StopSending {
            source: MediaSource::Camera
        }]
    );
    assert!(
        !w.state()
            .sources
            .iter()
            .any(|s| s.source == MediaSource::Camera)
    );
    // Stopping it again, or something never sent, is nothing.
    w.send(Command::StopSource(MediaSource::Camera));
    settle().await;
    assert!(a.received().is_empty());
}

/// A camera chosen anew is sent on the camera's sender with no new offer (`#swapCamera`), and
/// one replaced before its section comes is what the offer gives that section.
#[tokio::test(start_paused = true)]
async fn a_camera_is_replaced_on_its_sender_without_signalling() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    w.send(Command::StartSource {
        source: MediaSource::Camera,
        track: TrackId("camera-1".to_string()),
        external: false,
    });
    settle().await;
    a.received();
    pc.ops();
    // Replaced while its section is asked for, the offer gives it the new one.
    let second = TrackId("camera-2".to_string());
    w.send(Command::ReplaceSource {
        source: MediaSource::Camera,
        track: second.clone(),
    });
    settle().await;
    assert!(pc.ops().is_empty(), "no sender has the camera yet");
    assert!(a.received().is_empty());
    a.offer(
        2,
        vec![
            slot("0", 0),
            sending("1", MediaSource::Microphone),
            sending("2", MediaSource::Camera),
        ],
    );
    settle().await;
    assert!(
        pc.ops()
            .contains(&Op::ReplaceTrack("2".to_string(), Some(second.clone())))
    );
    a.received();
    // Replaced while sent, the sender takes it at once.
    let third = TrackId("camera-3".to_string());
    w.send(Command::ReplaceSource {
        source: MediaSource::Camera,
        track: third.clone(),
    });
    settle().await;
    assert_eq!(
        pc.ops(),
        vec![Op::ReplaceTrack("2".to_string(), Some(third.clone()))]
    );
    assert!(
        a.received().is_empty(),
        "replacing a camera needs no signalling"
    );
    let state = w.state();
    let camera = state
        .sources
        .iter()
        .find(|s| s.source == MediaSource::Camera)
        .expect("the camera is still sent");
    assert_eq!(camera.track, third);
    // A camera not sent is not started by a replacement.
    w.send(Command::StopSource(MediaSource::Camera));
    settle().await;
    pc.ops();
    a.received();
    w.send(Command::ReplaceSource {
        source: MediaSource::Camera,
        track: TrackId("camera-4".to_string()),
    });
    settle().await;
    assert!(pc.ops().is_empty());
    assert!(a.received().is_empty());
    assert!(
        !w.state()
            .sources
            .iter()
            .any(|s| s.source == MediaSource::Camera)
    );
}

/// A screen replaced while shared from outside goes on the capture connection's sender.
#[tokio::test(start_paused = true)]
async fn a_shared_screen_is_replaced_on_the_capture_connection() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let call_pc = w.pcs.latest();
    start_share(&w);
    settle().await;
    a.capture_offer(1, share_sections());
    settle().await;
    let capture_pc = w.pcs.latest();
    capture_pc.ops();
    call_pc.ops();
    a.received();
    let other = TrackId("share-video-2".to_string());
    w.send(Command::ReplaceSource {
        source: MediaSource::Screen,
        track: other.clone(),
    });
    settle().await;
    assert_eq!(
        capture_pc.ops(),
        vec![Op::ReplaceTrack("0".to_string(), Some(other))]
    );
    assert!(call_pc.ops().is_empty());
    assert!(a.received().is_empty());
}

/// A camera the sender will not take in place of the one sent stops, refused with WebRTC's
/// reason, so the state never names a camera the call does not carry (`#swapCamera`'s
/// `unsent`).
#[tokio::test(start_paused = true)]
async fn a_camera_the_sender_will_not_take_stops_and_says_why() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    w.send(Command::StartSource {
        source: MediaSource::Camera,
        track: TrackId("camera-1".to_string()),
        external: false,
    });
    settle().await;
    a.offer(
        2,
        vec![
            slot("0", 0),
            sending("1", MediaSource::Microphone),
            sending("2", MediaSource::Camera),
        ],
    );
    settle().await;
    a.received();
    pc.ops();
    pc.fail_next_replace();
    let second = TrackId("camera-2".to_string());
    w.send(Command::ReplaceSource {
        source: MediaSource::Camera,
        track: second.clone(),
    });
    settle().await;
    assert_eq!(
        pc.ops(),
        vec![
            Op::ReplaceTrack("2".to_string(), Some(second)),
            Op::ReplaceTrack("2".to_string(), None),
        ]
    );
    assert_eq!(
        a.received(),
        vec![ClientMessage::StopSending {
            source: MediaSource::Camera
        }]
    );
    let state = w.state();
    assert!(
        !state
            .sources
            .iter()
            .any(|s| s.source == MediaSource::Camera),
        "no camera is named sent: {:?}",
        state.sources
    );
    let refused = state.source_refused.expect("the camera is refused");
    assert_eq!(refused.source, MediaSource::Camera);
    assert_eq!(
        refused.refusal.detail,
        "WebRTC could not send it: the sender is gone"
    );
}

/// A shared screen the capture connection's sender will not take stops the share whole, refused
/// as its picture.
#[tokio::test(start_paused = true)]
async fn a_shared_screen_the_sender_will_not_take_stops_the_share() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    start_share(&w);
    settle().await;
    a.capture_offer(1, share_sections());
    settle().await;
    let capture_pc = w.pcs.latest();
    capture_pc.ops();
    a.received();
    capture_pc.fail_next_replace();
    w.send(Command::ReplaceSource {
        source: MediaSource::Screen,
        track: TrackId("share-video-2".to_string()),
    });
    settle().await;
    let state = w.state();
    assert!(
        !state
            .sources
            .iter()
            .any(|s| matches!(s.source, MediaSource::Screen | MediaSource::ScreenAudio)),
        "the share is stopped whole: {:?}",
        state.sources
    );
    let refused = state.source_refused.expect("the share is refused");
    assert_eq!(refused.source, MediaSource::Screen);
    let stopped = a.received();
    assert!(
        stopped.contains(&ClientMessage::StopSending {
            source: MediaSource::Screen
        }),
        "{stopped:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_screen_is_sent_as_picture_and_sound_and_a_source_without_its_grant_is_refused_here() {
    let w = World::new(0.5);
    let mut offer = Offer::to(w.channel, &[A]);
    offer.camera = false;
    let a = w.sockets.server(A);
    w.join(&offer).await;
    w.admit(&a).await;
    a.received();
    w.send(Command::StartSource {
        source: MediaSource::Camera,
        track: TrackId("camera-1".to_string()),
        external: false,
    });
    settle().await;
    assert!(a.received().is_empty());
    let refused = w.state().source_refused.clone().expect("refused");
    assert_eq!(refused.source, MediaSource::Camera);
    assert_eq!(refused.refusal.detail, "this call does not let you send it");
    w.send(Command::StartSource {
        source: MediaSource::Screen,
        track: TrackId("screen-1".to_string()),
        external: false,
    });
    w.send(Command::StartSource {
        source: MediaSource::ScreenAudio,
        track: TrackId("screen-audio-1".to_string()),
        external: false,
    });
    settle().await;
    assert_eq!(w.state().source_refused, None);
    assert_eq!(a.received().len(), 2);
    w.send(Command::StartSource {
        source: MediaSource::Screen,
        track: TrackId("screen-2".to_string()),
        external: false,
    });
    settle().await;
    assert_eq!(
        w.state().source_refused.clone().map(|r| r.refusal.detail),
        Some("already sending it".to_string())
    );
    w.pcs.latest().ops();
    a.offer(
        2,
        vec![
            slot("0", 0),
            sending("1", MediaSource::Screen),
            sending("2", MediaSource::ScreenAudio),
        ],
    );
    settle().await;
    let ops = w.pcs.latest().ops();
    assert!(ops.contains(&Op::SetEncoding(
        "1".to_string(),
        Some(25_000_000),
        Some(60.0)
    )));
    assert!(ops.contains(&Op::ReplaceTrack(
        "2".to_string(),
        Some(TrackId("screen-audio-1".to_string()))
    )));
    // The server takes the sections away (the grant gone): the sources go with them.
    a.offer(3, vec![slot("0", 0)]);
    settle().await;
    assert!(
        w.state()
            .sources
            .iter()
            .all(|s| s.source == MediaSource::Microphone),
        "the microphone, still asked for, waits for its section"
    );
    w.send(Command::ClearSourceRefusal);
    settle().await;
    assert_eq!(w.state().source_refused, None);
}

/// Asks for a camera and then a screen, the microphone already live, so two sources wait.
async fn two_waiting(w: &World, a: &FakeServer) {
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    a.send(&ServerMessage::Sending {
        source: MediaSource::Microphone,
    });
    settle().await;
    for (source, track) in [
        (MediaSource::Camera, "camera-1"),
        (MediaSource::Screen, "screen-1"),
    ] {
        w.send(Command::StartSource {
            source,
            track: TrackId(track.to_string()),
            external: false,
        });
    }
    settle().await;
    a.received();
}

fn sent_sources(state: &CallState) -> Vec<MediaSource> {
    state.sources.iter().map(|s| s.source).collect()
}

#[tokio::test(start_paused = true)]
async fn a_refused_send_naming_its_source_stops_that_one_alone() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    two_waiting(&w, &a).await;
    // The camera, asked for first, is the one refused; the screen asked for since still waits.
    a.send(&send_refused(
        MediaSource::Camera,
        "too many send frames",
        Some(3),
    ));
    settle().await;
    let state = w.state();
    assert_eq!(
        sent_sources(&state),
        vec![MediaSource::Microphone, MediaSource::Screen]
    );
    let refused = state.source_refused.expect("refused");
    assert_eq!(refused.source, MediaSource::Camera);
    assert_eq!(refused.refusal.retry_after_seconds, Some(3));
    assert_eq!(
        a.received(),
        vec![ClientMessage::StopSending {
            source: MediaSource::Camera
        }]
    );
    // A source named that is no longer asked for stops nothing.
    a.send(&send_refused(MediaSource::Camera, "again", None));
    settle().await;
    assert_eq!(
        sent_sources(&w.state()),
        vec![MediaSource::Microphone, MediaSource::Screen]
    );
    assert!(a.received().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_refused_send_naming_no_source_stops_every_source_waiting() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    two_waiting(&w, &a).await;
    // A voice server that predates `source` cannot say which it refused.
    a.send(&error("too many send frames", false, Some(3), Some("send")));
    settle().await;
    let state = w.state();
    assert_eq!(
        sent_sources(&state),
        vec![MediaSource::Microphone],
        "the live microphone is kept"
    );
    let refused = state.source_refused.expect("refused");
    assert_eq!(refused.refusal.retry_after_seconds, Some(3));
    assert_eq!(
        a.received(),
        vec![
            ClientMessage::StopSending {
                source: MediaSource::Camera
            },
            ClientMessage::StopSending {
                source: MediaSource::Screen
            },
        ],
        "a source the server took after all is stopped there too"
    );
}

#[tokio::test(start_paused = true)]
async fn a_refused_microphone_waiting_stops_with_the_rest_when_none_is_named() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    w.send(Command::StartSource {
        source: MediaSource::Camera,
        track: TrackId("camera-1".to_string()),
        external: false,
    });
    settle().await;
    a.received();
    a.send(&error("too many send frames", false, None, Some("send")));
    settle().await;
    assert!(w.state().sources.is_empty());
    assert_eq!(
        w.state().source_refused.map(|r| r.source),
        Some(MediaSource::Camera)
    );
}

#[tokio::test(start_paused = true)]
async fn grants_lost_stop_sources_and_a_grant_gained_sends_the_microphone() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    w.send(Command::StartSource {
        source: MediaSource::Camera,
        track: TrackId("camera-1".to_string()),
        external: false,
    });
    settle().await;
    a.offer(
        2,
        vec![
            slot("0", 0),
            sending("1", MediaSource::Microphone),
            sending("2", MediaSource::Camera),
        ],
    );
    settle().await;
    a.received();
    pc.ops();
    a.send(&ServerMessage::GrantsChanged {
        grants: Grants {
            speak: false,
            share_screen: true,
            camera: false,
            transfer_files: false,
        },
    });
    settle().await;
    let state = w.state();
    assert!(state.sources.is_empty());
    assert_eq!(state.microphone, None);
    assert!(!state.grants.speak && !state.grants.camera);
    let ops = pc.ops();
    assert!(ops.contains(&Op::ReplaceTrack("2".to_string(), None)));
    assert!(ops.contains(&Op::ReplaceTrack("1".to_string(), None)));
    assert_eq!(a.received().len(), 2);
    // The server takes the sections away.
    a.offer(3, vec![slot("0", 0)]);
    settle().await;
    // Speak is granted again: nothing is sent until a microphone is given.
    a.send(&ServerMessage::GrantsChanged {
        grants: Grants {
            speak: true,
            share_screen: true,
            camera: false,
            transfer_files: false,
        },
    });
    settle().await;
    a.received();
    assert!(w.state().sources.is_empty());
    w.send(Command::SetMicrophone(Some(TrackId("mic-2".to_string()))));
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::Send {
            source: MediaSource::Microphone,
            external: false
        }]
    );
    assert_eq!(w.state().sources[0].track, TrackId("mic-2".to_string()));
}

#[tokio::test(start_paused = true)]
async fn the_microphone_can_be_replaced_or_closed_while_sent() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    pc.ops();
    a.received();
    let other = TrackId("mic-2".to_string());
    w.send(Command::SetMicrophone(Some(other.clone())));
    settle().await;
    assert_eq!(
        pc.ops(),
        vec![Op::ReplaceTrack("1".to_string(), Some(other.clone()))]
    );
    assert!(
        a.received().is_empty(),
        "replacing a track needs no signalling"
    );
    assert_eq!(w.state().sources[0].track, other);
    // Replaced while muted, the new one waits for the unmute.
    w.send(Command::SetMuted(true));
    settle().await;
    pc.ops();
    w.send(Command::SetMicrophone(Some(TrackId("mic-3".to_string()))));
    settle().await;
    assert!(pc.ops().is_empty());
    a.received();
    w.send(Command::SetMicrophone(None));
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::StopSending {
            source: MediaSource::Microphone
        }]
    );
    assert!(w.state().sources.is_empty());
    assert_eq!(w.state().microphone, None);
}

#[tokio::test(start_paused = true)]
async fn participants_follow_the_frames() {
    let w = World::new(0.5);
    let (bob, carol) = (Uuid::now_v7(), Uuid::now_v7());
    let offer = Offer::to(w.channel, &[A]);
    let a = w.sockets.server(A);
    w.join(&offer).await;
    a.ready(
        w.session,
        w.user,
        vec![voice_protocol::signal::ParticipantInfo {
            user: bob,
            muted: true,
            deafened: false,
            held: false,
            speaking: false,
            sources: vec![SourceInfo {
                source: MediaSource::Microphone,
                paused: true,
            }],
        }],
        "secret",
    );
    settle().await;
    assert_eq!(w.state().participants.len(), 1);
    assert!(w.state().participants[0].muted);
    a.send(&ServerMessage::ParticipantJoined {
        user: carol,
        muted: false,
        deafened: true,
    });
    a.send(&ServerMessage::Speaking {
        user: carol,
        speaking: true,
    });
    a.send(&ServerMessage::Sources {
        user: carol,
        sources: vec![SourceInfo {
            source: MediaSource::Camera,
            paused: false,
        }],
    });
    settle().await;
    let carol_state = w.state().participants[1].clone();
    assert!(carol_state.deafened && carol_state.speaking);
    assert_eq!(carol_state.sources[0].source, MediaSource::Camera);
    // Bob joins again from another device: his participant starts afresh.
    a.send(&ServerMessage::ParticipantJoined {
        user: bob,
        muted: false,
        deafened: false,
    });
    settle().await;
    let state = w.state();
    assert_eq!(state.participants.len(), 2);
    let bob_state = state.participants.iter().find(|p| p.user == bob).unwrap();
    assert!(!bob_state.muted && bob_state.sources.is_empty());
    a.send(&ServerMessage::ParticipantLeft { user: carol });
    settle().await;
    assert_eq!(w.state().participants.len(), 1);
    // Frames a newer server adds, and the desktop helper's connection, are skipped.
    a.send_text(r#"{"type":"handRaised","user":"x"}"#.to_string());
    a.send(&ServerMessage::Offer {
        connection: ConnectionKind::Capture,
        revision: 9,
        sdp: "v=0 mids=c".to_string(),
        sections: Vec::new(),
    });
    settle().await;
    assert_eq!(w.state().participants.len(), 1);
    assert!(
        a.received()
            .iter()
            .all(|f| !matches!(f, ClientMessage::Answer { revision: 9, .. }))
    );
}

// --- Ending ---------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn each_kicked_reason_ends_or_rejoins_as_documented() {
    let ends = [
        (KickReason::Kicked, Some(EndedReason::Kicked)),
        (KickReason::AccessLost, Some(EndedReason::AccessLost)),
        (KickReason::Replaced, None),
        (KickReason::SignedOut, None),
    ];
    for (reason, ended) in ends {
        let w = World::new(0.5);
        let (_, a) = w.connected(A).await;
        a.received();
        a.send(&ServerMessage::Kicked { reason });
        settle().await;
        let state = w.state();
        assert_eq!(state.status, CallStatus::Idle, "{reason:?}");
        assert_eq!(state.ended_reason, ended, "{reason:?}");
        assert_eq!(state.channel, None);
        assert!(w.pcs.latest().is_closed());
        assert_eq!(a.received(), vec![ClientMessage::Leave]);
        assert_eq!(w.http.offers_asked(), 1, "{reason:?} is not rejoined");
        w.send(Command::AcknowledgeEnd);
        settle().await;
        assert_eq!(w.state().ended_reason, None);
    }
    for reason in [KickReason::ServerStopping, KickReason::ConnectionFailed] {
        let w = World::new(0.5);
        let (_, a) = w.connected(A).await;
        a.received();
        a.send(&ServerMessage::Kicked { reason });
        settle().await;
        let state = w.state();
        assert_eq!(state.status, CallStatus::Rejoining, "{reason:?}");
        assert_eq!(state.channel, Some(w.channel));
        assert_eq!(state.session, None);
        assert_eq!(
            state.microphone,
            Some(mic()),
            "a rejoin keeps the microphone"
        );
        assert_eq!(a.received(), vec![ClientMessage::Leave]);
        assert_eq!(w.http.offers_asked(), 1);
        advance(PAUSE - Duration::from_millis(1)).await;
        assert_eq!(w.http.offers_asked(), 1, "the pause is waited out");
        advance(Duration::from_millis(1)).await;
        assert_eq!(w.http.offers_asked(), 2, "{reason:?}");
        assert_eq!(a.connections(), 2);
        w.admit(&a).await;
        assert_eq!(w.pcs.count(), 2);
    }
}

#[tokio::test(start_paused = true)]
async fn the_api_servers_end_of_the_calls_own_session_is_followed() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let other = Uuid::now_v7();
    w.send(Command::SessionEnded {
        session: other,
        channel: w.channel,
        reason: SessionEndReason::ServerLost,
    });
    w.send(Command::SessionEnded {
        session: w.session,
        channel: other,
        reason: SessionEndReason::ServerLost,
    });
    w.send(Command::SessionEnded {
        session: w.session,
        channel: w.channel,
        reason: SessionEndReason::Empty,
    });
    settle().await;
    assert_eq!(w.state().status, CallStatus::Connected);
    w.send(Command::SessionEnded {
        session: w.session,
        channel: w.channel,
        reason: SessionEndReason::ServerRemoved,
    });
    settle().await;
    assert_eq!(w.state().status, CallStatus::Rejoining);
    advance(PAUSE).await;
    assert_eq!(w.http.offers_asked(), 2);
    w.admit(&a).await;
    // The end of the session the rejoin left behind changes nothing; an idle end ends it.
    w.send(Command::SessionEnded {
        session: w.session,
        channel: w.channel,
        reason: SessionEndReason::Idle,
    });
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Idle);
    assert_eq!(state.ended_reason, Some(EndedReason::Idle));
    assert_eq!(w.http.offers_asked(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_rejoin_whose_fresh_offer_fails_fails_the_call() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.set(Behaviour::Refuse);
    w.send(Command::SessionEnded {
        session: w.session,
        channel: w.channel,
        reason: SessionEndReason::ServerLost,
    });
    settle().await;
    advance(PAUSE).await;
    assert_eq!(w.http.offers_asked(), 2);
    let state = w.state();
    assert_eq!(state.status, CallStatus::Failed);
    assert_eq!(state.error_kind, Some(ErrorKind::Server));
    assert_eq!(state.microphone, None);
    advance(SILENCE).await;
    assert_eq!(
        w.http.offers_asked(),
        2,
        "a fresh offer is not asked for again"
    );
}

const RESTART: ClientMessage = ClientMessage::RestartIce {
    connection: ConnectionKind::Call,
};

#[tokio::test(start_paused = true)]
async fn a_lost_connection_asks_for_ice_restarts_every_interval_until_it_is_back() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    a.received();
    // Disconnected: the first restart waits an interval, since the network may come back alone.
    pc.report(ConnectionState::Disconnected);
    settle().await;
    assert!(a.received().is_empty());
    advance(ICE_RESTART_INTERVAL - Duration::from_millis(1)).await;
    assert!(a.received().is_empty());
    advance(Duration::from_millis(1)).await;
    assert_eq!(a.received(), vec![RESTART]);
    // Failing while already lost starts no second loop.
    pc.report(ConnectionState::Failed);
    settle().await;
    assert!(a.received().is_empty());
    // The server's own restart offer, and ours, are applied through it.
    pc.ops();
    a.offer(2, vec![slot("0", 0)]);
    settle().await;
    assert!(matches!(
        a.received().as_slice(),
        [ClientMessage::Answer { revision: 2, .. }]
    ));
    assert!(!pc.ops().is_empty());
    advance(ICE_RESTART_INTERVAL).await;
    assert_eq!(a.received(), vec![RESTART]);
    pc.report(ConnectionState::Connecting);
    pc.report(ConnectionState::Connected);
    settle().await;
    advance(ICE_RESTART_INTERVAL * 3).await;
    assert!(a.received().is_empty(), "back: no more restarts");
    assert_eq!(w.state().status, CallStatus::Connected);
    // Failed outright: the first restart is asked for at once.
    pc.report(ConnectionState::Failed);
    settle().await;
    assert_eq!(a.received(), vec![RESTART]);
    // The socket drops with the network and is resumed: the restarts go on over the new one.
    a.close();
    settle().await;
    advance(ICE_RESTART_INTERVAL).await;
    a.received();
    a.ready(w.session, w.user, Vec::new(), "secret-2");
    settle().await;
    assert_eq!(w.state().status, CallStatus::Connected);
    advance(ICE_RESTART_INTERVAL).await;
    assert_eq!(a.received(), vec![RESTART]);
    pc.report(ConnectionState::Connected);
    advance(ICE_RESTART_INTERVAL * 2).await;
    assert!(a.received().is_empty());
    assert_eq!(w.http.offers_asked(), 1, "never rejoined");
}

#[tokio::test(start_paused = true)]
async fn a_connection_lost_for_the_limit_is_rejoined() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    a.received();
    pc.report(ConnectionState::Failed);
    settle().await;
    let mut restarts = a.received().len();
    let mut elapsed = Duration::ZERO;
    while elapsed + ICE_RESTART_INTERVAL < ICE_RECOVERY_LIMIT {
        advance(ICE_RESTART_INTERVAL).await;
        elapsed += ICE_RESTART_INTERVAL;
        restarts += a.received().iter().filter(|f| **f == RESTART).count();
        assert_eq!(w.state().status, CallStatus::Connected, "at {elapsed:?}");
    }
    assert_eq!(restarts, 8, "eight restarts in half a minute");
    advance(ICE_RESTART_INTERVAL).await;
    assert_eq!(w.state().status, CallStatus::Rejoining);
    assert_eq!(a.received(), vec![ClientMessage::Leave]);
    assert!(pc.is_closed());
    advance(PAUSE).await;
    assert_eq!(w.http.offers_asked(), 2);
    w.admit(&a).await;
    // The old loss's ticks reach nothing.
    advance(ICE_RECOVERY_LIMIT).await;
    assert_eq!(w.state().status, CallStatus::Connected);
    assert!(a.received().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_rejoined_call_asks_for_its_videos_with_ready() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let bob = Uuid::now_v7();
    let watched = vec![WatchedVideo {
        user: bob,
        source: MediaSource::Camera,
    }];
    w.send(Command::SetWatched(watched.clone()));
    settle().await;
    a.received();
    a.send(&ServerMessage::Kicked {
        reason: KickReason::ServerStopping,
    });
    settle().await;
    advance(PAUSE).await;
    a.received();
    a.ready(w.session, w.user, Vec::new(), "secret-2");
    settle().await;
    let frames = a.received();
    assert!(
        frames.contains(&ClientMessage::Watch {
            video: watched.clone()
        }),
        "watched before any offer or connection: {frames:?}"
    );
    assert_eq!(w.state().watching, watched);
}

#[tokio::test(start_paused = true)]
async fn a_fatal_error_mid_call_fails_it() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.send(&error("the call is gone", true, None, None));
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Failed);
    assert_eq!(state.error.as_deref(), Some("the call is gone"));
    assert_eq!(state.channel, Some(w.channel));
    assert!(w.pcs.latest().is_closed());
    assert_eq!(w.http.offers_asked(), 1);
}

// --- Resuming -------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn an_offer_restated_after_a_resume_gets_the_same_answer_and_no_negotiation() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    let answered = a.received();
    assert!(matches!(
        answered.as_slice(),
        [ClientMessage::Answer { revision: 2, .. }]
    ));
    pc.ops();
    // The socket drops before the answer reached the server, which offers revision 2 again.
    a.close();
    settle().await;
    a.received();
    a.ready(w.session, w.user, Vec::new(), "secret-2");
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    assert_eq!(a.received(), answered, "the very same answer frame");
    assert!(
        pc.ops().is_empty(),
        "nothing is asked of the peer connection"
    );
    assert_eq!(w.state().status, CallStatus::Connected);
    // The next revision is negotiated as usual.
    a.offer(
        3,
        vec![
            slot("0", 0),
            sending("1", MediaSource::Microphone),
            slot("2", 1),
        ],
    );
    settle().await;
    assert!(matches!(
        a.received().as_slice(),
        [ClientMessage::Answer { revision: 3, .. }]
    ));
    assert!(!pc.ops().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_watch_is_cut_to_the_videos_the_server_gives_sections_for() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    assert_eq!(w.state().max_watched_video, 25);
    let video: Vec<WatchedVideo> = (0..27)
        .map(|_| WatchedVideo {
            user: Uuid::now_v7(),
            source: MediaSource::Camera,
        })
        .collect();
    w.send(Command::SetWatched(video.clone()));
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::Watch {
            video: video[..25].to_vec()
        }]
    );
    assert_eq!(w.state().watching, video[..25]);
    w.send(Command::Leave);
    settle().await;
    assert_eq!(w.state().max_watched_video, 0);
}

#[tokio::test(start_paused = true)]
async fn a_dropped_socket_is_resumed_within_the_grace_with_media_kept() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    a.received();
    a.close();
    settle().await;
    let state = w.state();
    assert_eq!(
        state.status,
        CallStatus::Connected,
        "a resume within the grace keeps the call connected, as the web client's stays"
    );
    assert_eq!(
        state.session,
        Some(w.session),
        "the place in the call is kept"
    );
    assert_eq!(a.connections(), 2);
    assert_eq!(
        a.received(),
        vec![ClientMessage::Resume {
            secret: "secret-1".to_string()
        }]
    );
    let bob = Uuid::now_v7();
    a.ready(
        w.session,
        w.user,
        vec![voice_protocol::signal::ParticipantInfo {
            user: bob,
            muted: false,
            deafened: false,
            held: false,
            speaking: false,
            sources: Vec::new(),
        }],
        "secret-2",
    );
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Connected);
    assert_eq!(state.participants[0].user, bob);
    assert!(!pc.is_closed());
    assert_eq!(w.pcs.count(), 1);
    assert_eq!(w.http.offers_asked(), 1);
    // The server restates the sections where no offer is outstanding.
    pc.ops();
    a.sections(vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    assert_eq!(w.state().slots[0].track, Some(pc.received("0")));
    assert!(pc.ops().is_empty(), "restating answers nothing");
    // The secret rotated with the resume.
    a.received();
    a.close();
    settle().await;
    assert_eq!(a.connections(), 3);
    assert_eq!(
        a.received(),
        vec![ClientMessage::Resume {
            secret: "secret-2".to_string()
        }]
    );
    // An offer still outstanding is sent again with `ready`, and answered.
    a.ready(w.session, w.user, Vec::new(), "secret-3");
    a.offer(3, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    assert!(matches!(
        a.received().as_slice(),
        [ClientMessage::Answer { revision: 3, .. }]
    ));
    assert_eq!(w.state().status, CallStatus::Connected);
}

#[tokio::test(start_paused = true)]
async fn a_resume_the_server_refuses_rejoins_at_once() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.close();
    settle().await;
    a.received();
    a.send(&error(
        "there is nothing to resume; join the call again",
        true,
        None,
        None,
    ));
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Rejoining);
    assert_eq!(state.session, None);
    assert!(w.pcs.latest().is_closed());
    assert!(a.is_closed());
    advance(PAUSE).await;
    assert_eq!(w.http.offers_asked(), 2);
    assert_eq!(a.connections(), 3);
    w.admit(&a).await;
    assert_eq!(w.state().microphone, Some(mic()));
}

#[tokio::test(start_paused = true)]
async fn a_rejoin_after_a_refused_resume_takes_the_server_as_alive() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.close();
    settle().await;
    a.send(&error(
        "there is nothing to resume; join the call again",
        true,
        None,
        None,
    ));
    settle().await;
    a.set(Behaviour::Refuse);
    advance(PAUSE).await;
    assert_eq!(w.http.offers_asked(), 2);
    assert_eq!(
        w.state().status,
        CallStatus::Failed,
        "the server answered, so no second offer is waited for"
    );
}

#[tokio::test(start_paused = true)]
async fn a_socket_that_opens_after_its_candidate_was_given_up_is_closed_unused() {
    let w = World::new(0.5);
    let (a, b) = (w.sockets.server(A), w.sockets.server(B));
    a.set(Behaviour::After(READY_TIMEOUT + Duration::from_secs(1)));
    b.set(Behaviour::After(Duration::from_secs(2)));
    let offer = Offer::to(w.channel, &[A, B]);
    // Both answer their health check at once, so the ranking takes no time.
    w.join(&offer).await;
    advance(READY_TIMEOUT).await;
    assert_eq!(w.http.failures_reported(), vec![offer.candidates[0].0]);
    assert_eq!(a.connections(), 0);
    // The first candidate's socket opens while the second's is still being opened: it is not
    // taken for the second's.
    advance(Duration::from_secs(1)).await;
    assert_eq!(a.connections(), 1);
    assert!(a.is_closed());
    assert!(
        a.received().is_empty(),
        "nothing is said to a server given up on"
    );
    assert_eq!(b.connections(), 0);
    advance(Duration::from_secs(1)).await;
    assert_eq!(b.connections(), 1);
    w.admit(&b).await;
    assert_eq!(w.state().status, CallStatus::Connected);
}

#[tokio::test(start_paused = true)]
async fn a_resume_that_cannot_reach_the_server_is_retried_within_the_grace_then_rejoins_twice() {
    let w = World::new(0.5);
    let (offer, a) = w.connected(A).await;
    a.set(Behaviour::Refuse);
    a.close();
    settle().await;
    assert_eq!(w.state().status, CallStatus::Connected);
    let tries = || w.sockets.connected.lock().unwrap().len() - 1;
    assert_eq!(tries(), 1);
    // Tried again every pause while a try could still finish within the grace, the call
    // connected throughout.
    let mut elapsed = Duration::ZERO;
    while elapsed + PAUSE + PAUSE + READY_TIMEOUT <= RESUME_GRACE {
        advance(PAUSE).await;
        elapsed += PAUSE;
        assert_eq!(
            w.http.offers_asked(),
            1,
            "resuming, not rejoining, at {elapsed:?}"
        );
        assert_eq!(
            w.state().status,
            CallStatus::Connected,
            "still connected at {elapsed:?}"
        );
    }
    assert!(tries() > 2);
    assert_eq!(w.state().session, Some(w.session));
    // Past it, the channel is joined again after a pause, the offer naming the server the
    // call could not reach.
    advance(PAUSE).await;
    assert_eq!(w.state().status, CallStatus::Rejoining);
    assert_eq!(w.state().session, None);
    assert!(w.pcs.latest().is_closed());
    assert_eq!(w.http.offers_asked(), 1);
    advance(PAUSE).await;
    let server = offer.candidates[0].0;
    assert_eq!(w.http.unreachable_named(), vec![None, Some(server)]);
    // The API server found it answering and offers it again; it still cannot be reached, so
    // it is reported, and the rejoin waits out the silence and asks once more, naming it.
    assert_eq!(w.http.failures_reported(), vec![server]);
    assert_eq!(w.state().status, CallStatus::Rejoining);
    assert_eq!(w.state().microphone, Some(mic()));
    advance(SILENCE - Duration::from_millis(1)).await;
    assert_eq!(w.http.offers_asked(), 2);
    a.set(Behaviour::Scripted);
    advance(Duration::from_millis(1)).await;
    assert_eq!(
        w.http.unreachable_named(),
        vec![None, Some(server), Some(server)]
    );
    w.admit(&a).await;
    assert_eq!(w.state().status, CallStatus::Connected);
}

#[tokio::test(start_paused = true)]
async fn a_rejoin_offered_another_server_after_naming_its_own_joins_it_at_once() {
    let w = World::new(0.5);
    let (offer, a) = w.connected(A).await;
    let b = w.sockets.server(B);
    // The API server, finding the call's server gone, offers another.
    w.http.answer_join(Offer::to(w.channel, &[B]).response());
    a.set(Behaviour::Refuse);
    a.close();
    let mut elapsed = Duration::ZERO;
    while elapsed < RESUME_GRACE {
        advance(PAUSE).await;
        elapsed += PAUSE;
    }
    assert_eq!(
        w.http.unreachable_named(),
        vec![None, Some(offer.candidates[0].0)]
    );
    w.admit(&b).await;
    assert_eq!(w.state().status, CallStatus::Connected);
    assert_eq!(w.http.offers_asked(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_rejoin_waits_the_silence_its_offer_says() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    // The API server finds the server answering, and offers it again, saying its silence.
    let mut said = Offer::to(w.channel, &[A]);
    said.offer_silence_seconds = Some(8);
    w.http.answer_join(said.response());
    a.set(Behaviour::Refuse);
    a.close();
    let mut elapsed = Duration::ZERO;
    while w.http.offers_asked() < 2 {
        assert!(elapsed < RESUME_GRACE, "rejoined within the grace");
        advance(Duration::from_millis(1)).await;
        elapsed += Duration::from_millis(1);
    }
    settle().await;
    // Eight seconds, and an eighth more.
    advance(Duration::from_millis(8_999)).await;
    assert_eq!(w.http.offers_asked(), 2);
    advance(Duration::from_millis(1)).await;
    assert_eq!(w.http.offers_asked(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_resume_that_goes_unanswered_is_retried_and_a_second_failure_after_the_retry_fails() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.close();
    settle().await;
    assert_eq!(a.connections(), 2);
    advance(READY_TIMEOUT).await;
    assert!(a.is_closed(), "the unanswered resume socket is let go");
    advance(PAUSE).await;
    assert_eq!(a.connections(), 3);
    // Give up on resuming: the grace passes.
    a.set(Behaviour::Refuse);
    a.close();
    let mut elapsed = Duration::ZERO;
    while elapsed < RESUME_GRACE {
        advance(PAUSE).await;
        elapsed += PAUSE;
    }
    assert_eq!(w.http.offers_asked(), 2);
    advance(SILENCE).await;
    assert_eq!(w.http.offers_asked(), 3);
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Failed);
    assert_eq!(state.error_kind, Some(ErrorKind::Server));
    assert_eq!(state.microphone, None);
}

#[tokio::test(start_paused = true)]
async fn a_socket_closing_before_media_connects_is_the_candidates_failure() {
    let w = World::new(0.5);
    let (a, b) = (w.sockets.server(A), w.sockets.server(B));
    let offer = Offer::to(w.channel, &[A, B]);
    w.join(&offer).await;
    advance(PING_TIMEOUT).await;
    a.ready(w.session, w.user, Vec::new(), "secret");
    settle().await;
    a.close();
    settle().await;
    assert_eq!(w.http.failures_reported(), vec![offer.candidates[0].0]);
    assert_eq!(a.connections(), 1, "no resume while joining");
    w.admit(&b).await;
}

// --- Silence, reused sections, and what the user asked -----------------------------------------

#[tokio::test(start_paused = true)]
async fn muting_someone_for_me_tells_the_server_to_silence_them() {
    let w = World::new(0.5);
    let (bob, carol) = (Uuid::now_v7(), Uuid::now_v7());
    let offer = Offer::to(w.channel, &[A]);
    let a = w.sockets.server(A);
    w.join(&offer).await;
    a.ready(
        w.session,
        w.user,
        vec![voice_protocol::signal::ParticipantInfo {
            user: bob,
            muted: false,
            deafened: false,
            held: false,
            speaking: false,
            sources: Vec::new(),
        }],
        "secret-1",
    );
    settle().await;
    let frames = a.received();
    assert!(
        !frames
            .iter()
            .any(|f| matches!(f, ClientMessage::Silence { .. })),
        "a new place silences no one, which needs no saying: {frames:?}"
    );
    // Quieter is not silent.
    w.send(Command::SetUserVolume {
        user: bob,
        source: MediaSource::Microphone,
        gain: 0.5,
    });
    settle().await;
    assert!(a.received().is_empty());
    w.send(Command::SetUserMuted {
        user: bob,
        source: MediaSource::Microphone,
        muted: true,
    });
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::Silence {
            voices: vec![bob],
            shares: Vec::new()
        }]
    );
    // Someone not in the call is not named; once they join, they are silenced from the start.
    w.send(Command::SetUserVolume {
        user: carol,
        source: MediaSource::ScreenAudio,
        gain: 0.0,
    });
    settle().await;
    assert!(a.received().is_empty());
    a.send(&ServerMessage::ParticipantJoined {
        user: carol,
        muted: false,
        deafened: false,
    });
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::Silence {
            voices: vec![bob],
            shares: vec![carol]
        }]
    );
    // A volume above nothing is no silence; an unchanged set is not sent again.
    w.send(Command::SetUserVolume {
        user: bob,
        source: MediaSource::Microphone,
        gain: 2.0,
    });
    settle().await;
    assert!(
        a.received().is_empty(),
        "muted for me still, whatever the volume"
    );
    w.send(Command::SetUserMuted {
        user: bob,
        source: MediaSource::Microphone,
        muted: false,
    });
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::Silence {
            voices: Vec::new(),
            shares: vec![carol]
        }]
    );
    a.send(&ServerMessage::ParticipantLeft { user: carol });
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::Silence {
            voices: Vec::new(),
            shares: Vec::new()
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn the_silence_is_said_again_to_a_new_place_in_the_call_and_kept_through_a_resume() {
    let w = World::new(0.5);
    let bob = Uuid::now_v7();
    let (_, a) = w.connected(A).await;
    a.send(&ServerMessage::ParticipantJoined {
        user: bob,
        muted: false,
        deafened: false,
    });
    w.send(Command::SetUserMuted {
        user: bob,
        source: MediaSource::Microphone,
        muted: true,
    });
    settle().await;
    a.received();
    // Resumed: the server kept the silence, so it is not said again.
    a.close();
    settle().await;
    a.received();
    a.ready(
        w.session,
        w.user,
        vec![voice_protocol::signal::ParticipantInfo {
            user: bob,
            muted: false,
            deafened: false,
            held: false,
            speaking: false,
            sources: Vec::new(),
        }],
        "secret-2",
    );
    settle().await;
    assert!(a.received().is_empty());
    // Rejoined: a new place in the call starts with no one silenced, so it is said with `ready`.
    a.send(&ServerMessage::Kicked {
        reason: KickReason::ServerStopping,
    });
    settle().await;
    advance(PAUSE).await;
    a.received();
    a.ready(
        w.session,
        w.user,
        vec![voice_protocol::signal::ParticipantInfo {
            user: bob,
            muted: false,
            deafened: false,
            held: false,
            speaking: false,
            sources: Vec::new(),
        }],
        "secret-3",
    );
    settle().await;
    assert!(
        a.received().contains(&ClientMessage::Silence {
            voices: vec![bob],
            shares: Vec::new()
        }),
        "said before any offer"
    );
}

#[tokio::test(start_paused = true)]
async fn a_slot_moved_to_another_section_is_read_from_its_new_mid() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    let (bob, carol) = (Uuid::now_v7(), Uuid::now_v7());
    a.send(&ServerMessage::Slots {
        assignments: vec![SlotAssignment {
            slot: 0,
            user: Some(carol),
        }],
    });
    w.send(Command::SetUserVolume {
        user: carol,
        source: MediaSource::Microphone,
        gain: 2.0,
    });
    settle().await;
    assert_eq!(w.state().slots[0].track, Some(pc.received("0")));
    pc.ops();
    // The server moves slot 0 to mid 3 and gives mid 0 to Bob's camera.
    a.offer(2, vec![video("0", bob, MediaSource::Camera), slot("3", 0)]);
    settle().await;
    let state = w.state();
    assert_eq!(state.slots.len(), 1);
    assert_eq!(state.slots[0].track, Some(pc.received("3")));
    assert_eq!(state.slots[0].user, Some(carol));
    assert_eq!(state.videos[0].user, bob);
    assert_eq!(state.videos[0].track, pc.received("0"));
    assert!(state.share_audio.is_empty());
    assert!(
        pc.ops().contains(&Op::SetVolume("3".to_string(), 2.0)),
        "her volume follows her slot to its new section"
    );
}

#[tokio::test(start_paused = true)]
async fn a_video_section_reused_for_another_person_shows_that_person() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    let (bob, carol) = (Uuid::now_v7(), Uuid::now_v7());
    w.send(Command::SetUserMuted {
        user: carol,
        source: MediaSource::ScreenAudio,
        muted: true,
    });
    a.offer(
        2,
        vec![
            slot("0", 0),
            video("1", bob, MediaSource::Screen),
            share_audio("2", bob),
        ],
    );
    settle().await;
    let state = w.state();
    assert_eq!(state.videos[0].user, bob);
    assert_eq!(state.share_audio[0].user, bob);
    pc.ops();
    // Bob stops sharing and Carol starts: the server reuses both sections for her.
    a.offer(
        3,
        vec![
            slot("0", 0),
            video("1", carol, MediaSource::Screen),
            share_audio("2", carol),
        ],
    );
    settle().await;
    let state = w.state();
    assert_eq!(state.videos.len(), 1);
    assert_eq!(state.videos[0].user, carol);
    assert_eq!(state.videos[0].track, pc.received("1"));
    assert_eq!(state.share_audio.len(), 1);
    assert_eq!(state.share_audio[0].user, carol);
    assert!(
        pc.ops().contains(&Op::SetVolume("2".to_string(), 0.0)),
        "the reused section takes its new person's volume"
    );
}

#[tokio::test(start_paused = true)]
async fn a_hold_shows_at_once_and_is_lifted_only_on_the_servers_word() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    a.received();
    pc.ops();
    w.send(Command::SetMuted(true));
    settle().await;
    a.received();
    pc.ops();

    // Held beside the user's own mute: shown held at once, the frame carrying the mute and
    // deafen as they stand, and the microphone already off its sender for the mute.
    w.send(Command::SetHeld(true));
    settle().await;
    let state = w.state();
    assert!(state.held && state.muted && !state.deafened);
    assert_eq!(
        a.received(),
        vec![ClientMessage::SetState {
            muted: true,
            deafened: false,
            held: true
        }]
    );
    assert!(pc.ops().is_empty());
    // The server confirms it, the mute kept beside.
    a.send(&ServerMessage::ParticipantState {
        user: w.user,
        muted: true,
        deafened: false,
        held: true,
    });
    settle().await;
    assert!(w.state().held && w.state().muted);

    // Releasing waits for the server; the user's own mute stands after it.
    w.send(Command::SetHeld(false));
    settle().await;
    assert!(w.state().held, "the release waits for the server");
    assert_eq!(
        a.received(),
        vec![ClientMessage::SetState {
            muted: true,
            deafened: false,
            held: false
        }]
    );
    a.send(&ServerMessage::ParticipantState {
        user: w.user,
        muted: true,
        deafened: false,
        held: false,
    });
    settle().await;
    let state = w.state();
    assert!(!state.held && state.muted && !state.deafened);
    assert!(
        pc.ops().is_empty(),
        "still muted, the microphone stays off its sender"
    );

    // Held while unmuted: the microphone leaves its sender for the hold alone, and comes back
    // when the server lifts it.
    w.send(Command::SetMuted(false));
    a.send(&ServerMessage::ParticipantState {
        user: w.user,
        muted: false,
        deafened: false,
        held: false,
    });
    settle().await;
    assert_eq!(
        pc.ops(),
        vec![Op::ReplaceTrack("1".to_string(), Some(mic()))]
    );
    a.received();
    w.send(Command::SetHeld(true));
    settle().await;
    assert_eq!(pc.ops(), vec![Op::ReplaceTrack("1".to_string(), None)]);
    assert_eq!(
        a.received(),
        vec![ClientMessage::SetState {
            muted: false,
            deafened: false,
            held: true
        }]
    );
    // A `participantState` answering the earlier release never shows the user off hold once
    // they have asked for it again.
    a.send(&ServerMessage::ParticipantState {
        user: w.user,
        muted: false,
        deafened: false,
        held: false,
    });
    settle().await;
    assert!(w.state().held);
    assert!(pc.ops().is_empty());
    w.send(Command::SetHeld(false));
    a.send(&ServerMessage::ParticipantState {
        user: w.user,
        muted: false,
        deafened: false,
        held: false,
    });
    settle().await;
    assert!(!w.state().held);
    assert_eq!(
        pc.ops(),
        vec![Op::ReplaceTrack("1".to_string(), Some(mic()))]
    );
}

#[tokio::test(start_paused = true)]
async fn outside_a_call_the_hold_simply_is_the_state_and_a_join_carries_it() {
    let w = World::new(0.5);
    w.send(Command::SetHeld(true));
    settle().await;
    assert!(w.state().held);
    w.send(Command::SetHeld(false));
    settle().await;
    assert!(!w.state().held, "nothing to wait for outside a call");
    // Held before joining (a phone call under way): the join says so, and the microphone's
    // sender carries nothing from the start.
    w.send(Command::SetHeld(true));
    settle().await;
    let offer = Offer::to(w.channel, &[A]);
    let a = w.sockets.server(A);
    w.join(&offer).await;
    let frames = w.admit(&a).await;
    assert!(frames.contains(&ClientMessage::SetState {
        muted: false,
        deafened: false,
        held: true
    }));
    assert!(w.state().held);
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    assert!(
        w.pcs
            .latest()
            .ops()
            .contains(&Op::ReplaceTrack("1".to_string(), None))
    );
}

#[tokio::test(start_paused = true)]
async fn a_refused_release_leaves_the_call_on_hold() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    w.send(Command::SetHeld(true));
    settle().await;
    w.send(Command::SetHeld(false));
    settle().await;
    a.received();
    a.send(&error(
        "too many setState frames",
        false,
        Some(3),
        Some("setState"),
    ));
    settle().await;
    assert!(w.state().held);
    assert_eq!(
        w.state()
            .state_refused
            .as_ref()
            .map(|r| r.retry_after_seconds),
        Some(Some(3))
    );
    // The next request carries the hold as it stands, not the refused release.
    w.send(Command::SetDeafened(true));
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::SetState {
            muted: false,
            deafened: true,
            held: true
        }]
    );
    w.send(Command::Leave);
    settle().await;
    assert!(!w.state().held, "idle, nothing is held");
}

#[tokio::test(start_paused = true)]
async fn the_others_on_hold_follow_ready_and_participant_state() {
    let w = World::new(0.5);
    let (bob, carol) = (Uuid::now_v7(), Uuid::now_v7());
    let offer = Offer::to(w.channel, &[A]);
    let a = w.sockets.server(A);
    w.join(&offer).await;
    a.ready(
        w.session,
        w.user,
        vec![
            voice_protocol::signal::ParticipantInfo {
                user: bob,
                muted: false,
                deafened: false,
                held: true,
                speaking: false,
                sources: Vec::new(),
            },
            voice_protocol::signal::ParticipantInfo {
                user: carol,
                muted: false,
                deafened: false,
                held: false,
                speaking: false,
                sources: Vec::new(),
            },
        ],
        "secret",
    );
    settle().await;
    let held = |state: &voice_client::state::CallState| -> Vec<Uuid> {
        state
            .participants
            .iter()
            .filter(|p| p.held)
            .map(|p| p.user)
            .collect()
    };
    assert_eq!(held(&w.state()), vec![bob]);
    assert!(!w.state().held, "another's hold is not the user's");
    // Carol is put on hold and Bob taken off it; their mute and deafen come with the frame.
    a.send(&ServerMessage::ParticipantState {
        user: carol,
        muted: true,
        deafened: false,
        held: true,
    });
    a.send(&ServerMessage::ParticipantState {
        user: bob,
        muted: false,
        deafened: false,
        held: false,
    });
    settle().await;
    assert_eq!(held(&w.state()), vec![carol]);
    assert!(
        w.state()
            .participants
            .iter()
            .any(|p| p.user == carol && p.muted)
    );
    // A `participantState` without `held` (an older server) reads as not held, and someone
    // joining anew is not on hold.
    a.send_text(format!(
        r#"{{"type":"participantState","user":"{carol}","muted":true,"deafened":false}}"#
    ));
    a.send(&ServerMessage::ParticipantJoined {
        user: bob,
        muted: false,
        deafened: false,
    });
    settle().await;
    assert!(held(&w.state()).is_empty());
    assert!(!w.state().held);
}

#[tokio::test(start_paused = true)]
async fn a_ready_after_a_resume_carries_who_is_on_hold() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    w.send(Command::SetHeld(true));
    settle().await;
    a.received();
    a.close();
    settle().await;
    assert_eq!(w.state().status, CallStatus::Connected);
    assert!(w.state().held, "the hold stands through the resume");
    let bob = Uuid::now_v7();
    a.ready(
        w.session,
        w.user,
        vec![voice_protocol::signal::ParticipantInfo {
            user: bob,
            muted: false,
            deafened: true,
            held: true,
            speaking: false,
            sources: Vec::new(),
        }],
        "secret-2",
    );
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Connected);
    assert!(state.participants[0].held && state.participants[0].deafened);
    assert!(
        state.held,
        "the server keeps the participant's hold across a resume"
    );
    // Nothing is asked again on the resumed socket: the server kept the state.
    assert!(
        !a.received()
            .iter()
            .any(|f| matches!(f, ClientMessage::SetState { .. }))
    );
}

#[tokio::test(start_paused = true)]
async fn what_is_asked_while_the_socket_is_down_is_asked_again_once_the_call_is_taken_back() {
    let w = World::new(0.5);
    let bob = Uuid::now_v7();
    let (_, a) = w.connected(A).await;
    a.received();
    a.close();
    settle().await;
    assert_eq!(w.state().status, CallStatus::Connected);
    // Asked of a socket that is gone: shown at once, as in a connected call, and lost there.
    w.send(Command::SetMuted(true));
    let watched = vec![WatchedVideo {
        user: bob,
        source: MediaSource::Camera,
    }];
    w.send(Command::SetWatched(watched.clone()));
    settle().await;
    assert!(w.state().muted);
    assert_eq!(w.state().watching, watched);
    assert_eq!(
        a.received(),
        vec![ClientMessage::Resume {
            secret: "secret-1".to_string()
        }],
        "the dropped socket carried nothing"
    );
    a.ready(w.session, w.user, Vec::new(), "secret-2");
    settle().await;
    assert_eq!(w.state().status, CallStatus::Connected);
    let again = a.received();
    assert!(
        again.contains(&ClientMessage::SetState {
            muted: true,
            deafened: false,
            held: false
        }),
        "the mute is asked again: {again:?}"
    );
    assert!(
        again.contains(&ClientMessage::Watch { video: watched }),
        "the watch is asked again: {again:?}"
    );
    // The second drop, with nothing asked meanwhile, asks nothing again.
    a.close();
    settle().await;
    a.received();
    a.ready(w.session, w.user, Vec::new(), "secret-3");
    settle().await;
    assert!(a.received().is_empty());
}

// --- The capture connection ---------------------------------------------------------------------

/// Asks to send a screen and its sound from outside the call connection.
fn start_share(w: &World) {
    w.send(Command::StartSource {
        source: MediaSource::Screen,
        track: TrackId("share-video".to_string()),
        external: true,
    });
    w.send(Command::StartSource {
        source: MediaSource::ScreenAudio,
        track: TrackId("share-audio".to_string()),
        external: true,
    });
}

fn share_sections() -> Vec<Section> {
    vec![
        sending("0", MediaSource::Screen),
        sending("1", MediaSource::ScreenAudio),
    ]
}

#[tokio::test(start_paused = true)]
async fn a_share_sent_from_outside_goes_on_a_capture_connection_of_its_own() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let call_pc = w.pcs.latest();
    a.received();
    start_share(&w);
    settle().await;
    assert_eq!(
        a.received(),
        vec![
            ClientMessage::Send {
                source: MediaSource::Screen,
                external: true
            },
            ClientMessage::Send {
                source: MediaSource::ScreenAudio,
                external: true
            },
        ]
    );
    let sources = w.state().sources;
    assert!(
        sources
            .iter()
            .filter(|s| s.external)
            .map(|s| s.source)
            .eq([MediaSource::Screen, MediaSource::ScreenAudio]),
        "{sources:?}"
    );
    assert_eq!(
        w.pcs.count(),
        1,
        "the connection waits for the server's offer"
    );
    // The capture offer: a second peer connection, made for the capture connection, answers
    // it with the share's tracks on its sections, the picture bounded as a screen's is.
    call_pc.ops();
    a.capture_offer(1, share_sections());
    settle().await;
    assert_eq!(w.pcs.count(), 2);
    let capture_pc = w.pcs.latest();
    assert_eq!(capture_pc.kind, PeerConnectionKind::Capture);
    assert_eq!(call_pc.kind, PeerConnectionKind::Call);
    let ops = capture_pc.ops();
    assert!(ops.contains(&Op::SetDirection("0".to_string(), Direction::SendOnly)));
    assert!(ops.contains(&Op::ReplaceTrack(
        "0".to_string(),
        Some(TrackId("share-video".to_string()))
    )));
    assert!(ops.contains(&Op::ReplaceTrack(
        "1".to_string(),
        Some(TrackId("share-audio".to_string()))
    )));
    assert!(ops.contains(&Op::SetEncoding(
        "0".to_string(),
        Some(25_000_000),
        Some(60.0)
    )));
    assert!(
        call_pc.ops().is_empty(),
        "the call connection is left alone"
    );
    assert!(matches!(
        a.received().as_slice(),
        [ClientMessage::Answer {
            connection: ConnectionKind::Capture,
            revision: 1,
            ..
        }]
    ));
    // The call connection's own offer carries no share track.
    a.offer(2, vec![slot("0", 0), sending("1", MediaSource::Microphone)]);
    settle().await;
    let ops = call_pc.ops();
    assert!(ops.iter().all(|op| !matches!(
        op,
        Op::ReplaceTrack(_, Some(TrackId(track))) if track.starts_with("share")
    )));
    a.received();
    a.send(&ServerMessage::Sending {
        source: MediaSource::Screen,
    });
    a.send(&ServerMessage::Sending {
        source: MediaSource::ScreenAudio,
    });
    settle().await;
    assert!(
        w.state()
            .sources
            .iter()
            .filter(|s| s.external)
            .all(|s| s.live)
    );
    // The offer restated after a resume gets the same answer and no negotiation.
    capture_pc.ops();
    a.capture_offer(1, share_sections());
    settle().await;
    assert!(capture_pc.ops().is_empty());
    assert!(matches!(
        a.received().as_slice(),
        [ClientMessage::Answer {
            connection: ConnectionKind::Capture,
            revision: 1,
            ..
        }]
    ));
    // Stopping the picture takes its track off; stopping the sound, the last external source,
    // closes the capture connection, as the server lets its own go with the last one.
    w.send(Command::StopSource(MediaSource::Screen));
    settle().await;
    assert_eq!(
        capture_pc.ops(),
        vec![Op::ReplaceTrack("0".to_string(), None)]
    );
    assert_eq!(
        a.received(),
        vec![ClientMessage::StopSending {
            source: MediaSource::Screen
        }]
    );
    assert!(!capture_pc.is_closed());
    w.send(Command::StopSource(MediaSource::ScreenAudio));
    settle().await;
    assert!(capture_pc.is_closed());
    assert!(!call_pc.is_closed());
    assert!(w.state().sources.iter().all(|s| !s.external));
    assert_eq!(w.state().status, CallStatus::Connected);
}

#[tokio::test(start_paused = true)]
async fn a_capture_connection_that_cannot_be_made_or_negotiated_ends_the_share_alone() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.received();
    start_share(&w);
    settle().await;
    a.received();
    w.pcs.fail_create.store(true, Ordering::SeqCst);
    a.capture_offer(1, share_sections());
    settle().await;
    w.pcs.fail_create.store(false, Ordering::SeqCst);
    assert_eq!(w.pcs.count(), 1);
    assert!(w.state().sources.iter().all(|s| !s.external));
    let refused = w
        .state()
        .source_refused
        .clone()
        .expect("the share is refused");
    assert_eq!(refused.source, MediaSource::Screen);
    assert!(
        refused.refusal.detail.contains("could not be made"),
        "{refused:?}"
    );
    assert_eq!(
        a.received(),
        vec![
            ClientMessage::StopSending {
                source: MediaSource::Screen
            },
            ClientMessage::StopSending {
                source: MediaSource::ScreenAudio
            },
        ]
    );
    assert_eq!(w.state().status, CallStatus::Connected);
    // An offer that cannot be applied ends the share the same way; the call is not rejoined.
    start_share(&w);
    settle().await;
    a.received();
    a.capture_offer(2, share_sections());
    settle().await;
    let capture_pc = w.pcs.latest();
    assert_eq!(capture_pc.kind, PeerConnectionKind::Capture);
    a.received();
    capture_pc.fail_next_remote();
    a.capture_offer(3, share_sections());
    settle().await;
    assert!(capture_pc.is_closed());
    assert!(w.state().sources.iter().all(|s| !s.external));
    assert!(
        w.state()
            .source_refused
            .clone()
            .is_some_and(|r| r.refusal.detail.contains("could not be applied"))
    );
    assert_eq!(w.state().status, CallStatus::Connected);
    assert_eq!(w.http.offers_asked(), 1, "no rejoin");
}

#[tokio::test(start_paused = true)]
async fn a_lost_capture_connection_asks_for_its_own_ice_restarts_and_ends_the_share_at_the_limit() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.received();
    start_share(&w);
    settle().await;
    a.capture_offer(1, share_sections());
    settle().await;
    let capture_pc = w.pcs.latest();
    a.received();
    capture_pc.report(ConnectionState::Connected);
    capture_pc.report(ConnectionState::Failed);
    settle().await;
    let restart = ClientMessage::RestartIce {
        connection: ConnectionKind::Capture,
    };
    assert_eq!(a.received(), vec![restart.clone()]);
    advance(ICE_RESTART_INTERVAL).await;
    assert_eq!(a.received(), vec![restart.clone()]);
    capture_pc.report(ConnectionState::Connected);
    settle().await;
    advance(ICE_RESTART_INTERVAL * 2).await;
    assert!(a.received().is_empty(), "back: no more restarts");
    assert!(w.state().sources.iter().any(|s| s.external));
    // Lost for the limit: the share ends and the call goes on.
    capture_pc.report(ConnectionState::Disconnected);
    settle().await;
    let mut elapsed = Duration::ZERO;
    while elapsed + ICE_RESTART_INTERVAL < ICE_RECOVERY_LIMIT {
        advance(ICE_RESTART_INTERVAL).await;
        elapsed += ICE_RESTART_INTERVAL;
        assert_eq!(a.received(), vec![restart.clone()], "at {elapsed:?}");
        assert!(!capture_pc.is_closed(), "at {elapsed:?}");
    }
    advance(ICE_RESTART_INTERVAL).await;
    assert!(capture_pc.is_closed());
    assert!(w.state().sources.iter().all(|s| !s.external));
    assert!(
        w.state()
            .source_refused
            .clone()
            .is_some_and(|r| r.refusal.detail.contains("lost"))
    );
    assert_eq!(w.state().status, CallStatus::Connected);
    assert!(!w.pcs.created.lock().unwrap()[0].is_closed());
}

#[tokio::test(start_paused = true)]
async fn the_server_stopping_the_share_is_followed_and_leaving_closes_the_capture_connection() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.received();
    start_share(&w);
    settle().await;
    a.capture_offer(1, share_sections());
    settle().await;
    let capture_pc = w.pcs.latest();
    for source in [
        MediaSource::Microphone,
        MediaSource::Screen,
        MediaSource::ScreenAudio,
    ] {
        a.send(&ServerMessage::Sending { source });
    }
    settle().await;
    a.received();
    // The capture connection failed at the server: it refuses each source sent on it by name,
    // and tells everyone, this client included, what this client still sends.
    for source in [MediaSource::Screen, MediaSource::ScreenAudio] {
        a.send(&send_refused(
            source,
            "the game capture's connection to the voice server failed",
            None,
        ));
    }
    a.send(&ServerMessage::Sources {
        user: w.user,
        sources: vec![SourceInfo {
            source: MediaSource::Microphone,
            paused: false,
        }],
    });
    settle().await;
    assert!(capture_pc.is_closed());
    assert_eq!(sent_sources(&w.state()), vec![MediaSource::Microphone]);
    assert_eq!(
        w.state().source_refused.clone().map(|r| r.source),
        Some(MediaSource::Screen),
        "the share's, refused as its picture"
    );
    assert_eq!(w.state().status, CallStatus::Connected);
    // Started again, the share goes on a new capture connection; leaving closes it.
    w.send(Command::ClearSourceRefusal);
    start_share(&w);
    settle().await;
    a.capture_offer(2, share_sections());
    settle().await;
    let again = w.pcs.latest();
    assert_eq!(again.kind, PeerConnectionKind::Capture);
    assert!(!Arc::ptr_eq(&again, &capture_pc));
    w.send(Command::Leave);
    settle().await;
    assert!(again.is_closed());
    assert_eq!(w.state().status, CallStatus::Idle);
    assert!(w.state().sources.is_empty());
}

#[tokio::test(start_paused = true)]
async fn capture_sections_restated_drop_a_source_the_server_took_away() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.received();
    start_share(&w);
    settle().await;
    a.capture_offer(1, share_sections());
    settle().await;
    let capture_pc = w.pcs.latest();
    a.capture_sections(vec![sending("0", MediaSource::Screen)]);
    settle().await;
    let external: Vec<MediaSource> = w
        .state()
        .sources
        .iter()
        .filter(|s| s.external)
        .map(|s| s.source)
        .collect();
    assert_eq!(external, vec![MediaSource::Screen]);
    assert!(!capture_pc.is_closed());
    a.capture_sections(Vec::new());
    settle().await;
    assert!(w.state().sources.iter().all(|s| !s.external));
    assert!(capture_pc.is_closed());
}

#[tokio::test(start_paused = true)]
async fn a_share_stays_on_its_capture_connection_through_a_resume_within_the_grace() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let call_pc = w.pcs.latest();
    a.received();
    start_share(&w);
    settle().await;
    a.capture_offer(1, share_sections());
    settle().await;
    let capture_pc = w.pcs.latest();
    assert_eq!(capture_pc.kind, PeerConnectionKind::Capture);
    a.send(&ServerMessage::Sending {
        source: MediaSource::Screen,
    });
    a.send(&ServerMessage::Sending {
        source: MediaSource::ScreenAudio,
    });
    settle().await;
    a.received();
    capture_pc.ops();
    // The socket drops: the server keeps the participant and both connections for the grace,
    // and the share goes on, the call connected throughout.
    a.close();
    settle().await;
    let state = w.state();
    assert_eq!(state.status, CallStatus::Connected);
    let external_live = |state: &CallState| {
        state
            .sources
            .iter()
            .filter(|s| s.external)
            .map(|s| (s.source, s.live))
            .collect::<Vec<_>>()
    };
    let share = vec![
        (MediaSource::Screen, true),
        (MediaSource::ScreenAudio, true),
    ];
    assert_eq!(external_live(&state), share, "the share is still sent");
    assert!(!capture_pc.is_closed());
    assert_eq!(
        a.received(),
        vec![ClientMessage::Resume {
            secret: "secret-1".to_string()
        }]
    );
    // The resume restates the capture offer still outstanding, with the same revision: it gets
    // the same answer and nothing is negotiated anew, so the share's tracks stay where they are.
    a.ready(w.session, w.user, Vec::new(), "secret-2");
    a.capture_offer(1, share_sections());
    settle().await;
    assert!(matches!(
        a.received().as_slice(),
        [ClientMessage::Answer {
            connection: ConnectionKind::Capture,
            revision: 1,
            ..
        }]
    ));
    assert!(capture_pc.ops().is_empty(), "restating answers nothing");
    assert_eq!(w.pcs.count(), 2, "neither connection is made again");
    assert!(!call_pc.is_closed() && !capture_pc.is_closed());
    let state = w.state();
    assert_eq!(state.status, CallStatus::Connected);
    assert_eq!(external_live(&state), share);
    // Stopping the share afterwards goes over the new socket and closes the capture connection.
    w.send(Command::StopSource(MediaSource::Screen));
    w.send(Command::StopSource(MediaSource::ScreenAudio));
    settle().await;
    assert!(capture_pc.is_closed());
    assert_eq!(
        a.received(),
        vec![
            ClientMessage::StopSending {
                source: MediaSource::Screen
            },
            ClientMessage::StopSending {
                source: MediaSource::ScreenAudio
            },
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn the_servers_word_on_sources_alone_lets_the_capture_connection_go() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.received();
    start_share(&w);
    settle().await;
    a.capture_offer(1, share_sections());
    settle().await;
    let capture_pc = w.pcs.latest();
    for source in [
        MediaSource::Microphone,
        MediaSource::Screen,
        MediaSource::ScreenAudio,
    ] {
        a.send(&ServerMessage::Sending { source });
    }
    settle().await;
    assert!(!capture_pc.is_closed());
    // The server names what this client sends without the share, and no error answered a
    // `send`: the share was stopped at the server, so its sources are forgotten and the
    // capture connection let go with the last of them, the call untouched.
    a.send(&ServerMessage::Sources {
        user: w.user,
        sources: vec![SourceInfo {
            source: MediaSource::Microphone,
            paused: false,
        }],
    });
    settle().await;
    assert!(capture_pc.is_closed());
    assert!(w.state().sources.iter().all(|s| !s.external));
    assert_eq!(w.state().status, CallStatus::Connected);
    assert!(w.state().source_refused.is_none());
}

// --- A capture connection held outside the platform's WebRTC ---------------------------------

/// A sender outside the platform's WebRTC, as the desktop's capture helper is: it answers each
/// offer with `answer-{revision}`, or fails while `fail` is set, and counts its stops.
#[derive(Default)]
struct Helper {
    offers: std::sync::Mutex<Vec<CaptureOffer>>,
    fail: std::sync::atomic::AtomicBool,
    stops: std::sync::atomic::AtomicUsize,
}

impl Helper {
    fn revisions(&self) -> Vec<u64> {
        self.offers
            .lock()
            .unwrap()
            .iter()
            .map(|offer| offer.revision)
            .collect()
    }

    fn stops(&self) -> usize {
        self.stops.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl OutsideSender for Helper {
    async fn answer(&self, offer: CaptureOffer) -> Result<String, String> {
        let revision = offer.revision;
        self.offers.lock().unwrap().push(offer);
        if self.fail.load(Ordering::SeqCst) {
            Err("no such application".to_string())
        } else {
            Ok(format!("answer-{revision}"))
        }
    }

    fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
    }
}

/// A share as the Linux desktop sends one: the picture on the call's connection, its sound from
/// the capture helper.
fn start_mixed_share(w: &World, helper: &Arc<Helper>) {
    w.send(Command::StartSource {
        source: MediaSource::Screen,
        track: TrackId("screen".to_string()),
        external: false,
    });
    w.send(Command::StartOutside {
        sources: vec![MediaSource::ScreenAudio],
        track: TrackId("helper".to_string()),
        sender: Outside(helper.clone()),
    });
}

fn sound_sections() -> Vec<Section> {
    vec![sending("0", MediaSource::ScreenAudio)]
}

#[tokio::test(start_paused = true)]
async fn a_sound_sent_from_outside_is_answered_by_its_sender() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.received();
    let helper = Arc::new(Helper::default());
    start_mixed_share(&w, &helper);
    settle().await;
    assert_eq!(
        a.received(),
        vec![
            ClientMessage::Send {
                source: MediaSource::Screen,
                external: false
            },
            ClientMessage::Send {
                source: MediaSource::ScreenAudio,
                external: true
            },
        ]
    );
    // The capture connection's offer goes to the sender, not to a peer connection of the
    // platform's, and its answer to the server as the capture connection's.
    a.capture_offer(1, sound_sections());
    settle().await;
    assert_eq!(w.pcs.count(), 1, "no peer connection is made for it");
    assert_eq!(helper.revisions(), vec![1]);
    assert_eq!(
        helper.offers.lock().unwrap()[0].sections,
        sound_sections(),
        "the sender is told what each section carries"
    );
    assert_eq!(
        a.received(),
        vec![ClientMessage::Answer {
            connection: ConnectionKind::Capture,
            revision: 1,
            sdp: "answer-1".to_string(),
        }]
    );
    // An offer restated after a resume gets the same answer without asking the sender; a new
    // one is the sender's to answer.
    a.capture_offer(1, sound_sections());
    settle().await;
    assert_eq!(helper.revisions(), vec![1]);
    assert_eq!(
        a.received(),
        vec![ClientMessage::Answer {
            connection: ConnectionKind::Capture,
            revision: 1,
            sdp: "answer-1".to_string(),
        }]
    );
    a.capture_offer(2, sound_sections());
    settle().await;
    assert_eq!(helper.revisions(), vec![1, 2]);
    assert!(matches!(
        a.received().as_slice(),
        [ClientMessage::Answer { revision: 2, sdp, .. }] if sdp == "answer-2"
    ));
    assert_eq!(helper.stops(), 0);
    // Stopping the sound, the last external source, lets the capture connection go: the sender
    // is stopped, once.
    w.send(Command::StopSource(MediaSource::ScreenAudio));
    settle().await;
    assert_eq!(
        a.received(),
        vec![ClientMessage::StopSending {
            source: MediaSource::ScreenAudio
        }]
    );
    assert_eq!(helper.stops(), 1);
    w.send(Command::StopSource(MediaSource::Screen));
    settle().await;
    assert_eq!(helper.stops(), 1);
    assert_eq!(w.state().status, CallStatus::Connected);
}

#[tokio::test(start_paused = true)]
async fn a_sender_outside_that_cannot_answer_ends_the_share_whole() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.received();
    let helper = Arc::new(Helper::default());
    helper.fail.store(true, Ordering::SeqCst);
    start_mixed_share(&w, &helper);
    settle().await;
    a.received();
    a.capture_offer(1, sound_sections());
    settle().await;
    assert_eq!(helper.revisions(), vec![1]);
    // The picture on the call's connection stops with the sound: the share is one.
    assert_eq!(
        a.received(),
        vec![
            ClientMessage::StopSending {
                source: MediaSource::Screen
            },
            ClientMessage::StopSending {
                source: MediaSource::ScreenAudio
            },
        ]
    );
    assert!(
        w.state()
            .sources
            .iter()
            .all(|s| s.source == MediaSource::Microphone)
    );
    assert_eq!(helper.stops(), 1);
    assert!(
        w.state().source_refused.is_none(),
        "what the sender said is its own to show"
    );
    assert_eq!(w.state().status, CallStatus::Connected);
}

#[tokio::test(start_paused = true)]
async fn a_refused_sound_from_outside_stops_the_share_whole() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.received();
    let helper = Arc::new(Helper::default());
    start_mixed_share(&w, &helper);
    settle().await;
    a.capture_offer(1, sound_sections());
    settle().await;
    a.received();
    a.send(&send_refused(MediaSource::ScreenAudio, "no room", None));
    settle().await;
    assert_eq!(
        a.received(),
        vec![
            ClientMessage::StopSending {
                source: MediaSource::ScreenAudio
            },
            ClientMessage::StopSending {
                source: MediaSource::Screen
            },
        ]
    );
    assert_eq!(helper.stops(), 1);
    let refused = w.state().source_refused.expect("the share is refused");
    assert_eq!(refused.source, MediaSource::Screen);
    assert_eq!(refused.refusal.detail, "no room");
}

#[tokio::test(start_paused = true)]
async fn leaving_stops_the_sender_outside_and_a_second_while_one_is_held_is_refused() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    a.received();
    let helper = Arc::new(Helper::default());
    start_mixed_share(&w, &helper);
    settle().await;
    a.capture_offer(1, sound_sections());
    settle().await;
    w.send(Command::Leave);
    settle().await;
    assert_eq!(helper.stops(), 1);
    // A second capture connection while one is held is refused, and its sender stopped unasked.
    let (_, a) = w.connected(A).await;
    a.received();
    let first = Arc::new(Helper::default());
    let second = Arc::new(Helper::default());
    start_mixed_share(&w, &first);
    w.send(Command::StartOutside {
        sources: vec![MediaSource::Camera],
        track: TrackId("helper-camera".to_string()),
        sender: Outside(second.clone()),
    });
    settle().await;
    assert_eq!(second.stops(), 1);
    assert!(second.revisions().is_empty());
    assert_eq!(first.stops(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_video_the_server_cannot_send_says_its_codec_until_it_can() {
    let w = World::new(0.5);
    let (_, a) = w.connected(A).await;
    let pc = w.pcs.latest();
    let bob = Uuid::now_v7();
    a.offer(2, vec![slot("0", 0), video("1", bob, MediaSource::Camera)]);
    settle().await;
    assert_eq!(w.state().videos[0].unplayable, None);
    let unplayable = |codec| Section {
        unplayable: codec,
        ..video("1", bob, MediaSource::Camera)
    };
    a.sections(vec![slot("0", 0), unplayable(Some(VideoCodec::H264))]);
    settle().await;
    let state = w.state();
    assert_eq!(state.videos.len(), 1);
    assert_eq!(state.videos[0].unplayable, Some(VideoCodec::H264));
    assert_eq!(state.videos[0].track, pc.received("1"));
    a.sections(vec![slot("0", 0), unplayable(None)]);
    settle().await;
    assert_eq!(w.state().videos[0].unplayable, None);
}
