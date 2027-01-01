//! A sender's packets lost on the way, through a real media thread on loopback.

mod common;

use common::{Peer, media, send, sending};
use std::time::Duration;
use uuid::Uuid;
use voice_media::peer::Synthetic;
use voice_media::{CallId, Command, Event, Media};
use voice_protocol::signal::{MediaSource, SectionContent};

const WAIT: Duration = Duration::from_secs(10);

/// RTP packets lost in a row, early in the connection: past half the 16-bit range that RTP's and
/// the transport-wide sequence numbers wrap in. The audio's own numbers move on only by what the
/// audio sent meanwhile, so it decrypts once the loss ends, carrying transport-wide numbers past
/// that half; the video's own numbers are past it too.
const LOST: u64 = 40_000;

/// Video fast enough that the loss takes seconds and begins before the connection has carried
/// half the range: about 4,500 packets a second.
const FAST_VIDEO: Synthetic = Synthetic::Video {
    kbps: 40_000.0,
    fps: 60.0,
};

/// How long the thread is watched once the loss ends: a register that took a number from before
/// the first as its maximum goes wrong once later numbers wrap back past it, within seconds at
/// this rate.
const WATCHED: Duration = Duration::from_secs(20);

/// What the process may grow by while the thread is watched. The connections hold a few MiB; a
/// transport-wide register reporting the gap between two numbers near each end of the 64-bit
/// range grows by hundreds of MiB a second.
const MEMORY_BOUND_MIB: u64 = 256;

fn resident_mib() -> u64 {
    let statm = std::fs::read_to_string("/proc/self/statm").expect("/proc/self/statm");
    let pages: u64 = statm
        .split_whitespace()
        .nth(1)
        .and_then(|pages| pages.parse().ok())
        .expect("statm's resident pages");
    pages * 4096 / (1024 * 1024)
}

async fn answers_census(media: &Media) -> bool {
    let (reply, census) = tokio::sync::oneshot::channel();
    send(media, Command::Census { reply });
    tokio::time::timeout(Duration::from_secs(1), census)
        .await
        .is_ok_and(|census| census.is_ok())
}

async fn connected(media: &Media, peer: &mut Peer) {
    peer.until(media, WAIT, |e| matches!(e, Event::Connected { .. }))
        .await
        .expect("the peer connects");
}

/// Opens `peer`'s microphone, loud, and waits for the server to have it.
async fn speak(media: &Media, peer: &mut Peer) {
    send(
        media,
        Command::Send {
            participant: peer.id,
            source: MediaSource::Microphone,
            external: false,
        },
    );
    let microphone = sending(MediaSource::Microphone);
    peer.until(media, WAIT, |e| {
        matches!(e, Event::Offer { sections, .. } if sections.iter().any(|s| s.content == microphone))
    })
    .await
    .expect("an offer of a section to send the microphone on");
    let mid = peer.mid_of(&microphone).unwrap();
    peer.settle(media).await;
    peer.send_audio(&mid, Some(-20));
    peer.until(media, WAIT, |e| {
        matches!(
            e,
            Event::Live {
                source: MediaSource::Microphone,
                ..
            }
        )
    })
    .await
    .expect("the microphone goes live");
}

/// Checks, at `at`, that the media thread answers, that Carol hears Dave, and that the process
/// has grown by no more than `MEMORY_BOUND_MIB` since `baseline`.
async fn holds_up_no_one(media: &Media, carol: &mut Peer, baseline: u64, at: &str) {
    assert!(answers_census(media).await, "the media thread answers {at}");
    assert!(
        heard(carol, Duration::from_millis(500)).await > 0,
        "Carol hears Dave {at}"
    );
    let grown = resident_mib().saturating_sub(baseline);
    assert!(
        grown <= MEMORY_BOUND_MIB,
        "the process grew by {grown} MiB {at}"
    );
}

/// Packets `listener` received over the next `within`, once it has drained what came before.
async fn heard(listener: &mut Peer, within: Duration) -> usize {
    listener.drain();
    tokio::time::sleep(within).await;
    listener.drain().len()
}

/// A sender whose packets are lost on the way for longer than half the sequence numbers' range,
/// early in its connection, holds up nobody else: the media thread goes on carrying another
/// call's audio and answering, and the process does not grow past `MEMORY_BOUND_MIB`, during the
/// loss and for `WATCHED` after it, while the sender's audio, and with it its transport-wide
/// numbers, arrives again.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_loss_early_in_a_connection_holds_up_no_one_else() {
    let media = media(16);
    let (first, second) = (CallId(Uuid::now_v7()), CallId(Uuid::now_v7()));
    let mut ann = Peer::join(&media, first, 1);
    let mut bob = Peer::join(&media, first, 2);
    let mut carol = Peer::join(&media, second, 3);
    let mut dave = Peer::join(&media, second, 4);
    for peer in [&mut ann, &mut bob, &mut carol, &mut dave] {
        connected(&media, peer).await;
    }

    speak(&media, &mut dave).await;
    carol.settle(&media).await;
    assert!(
        heard(&mut carol, Duration::from_millis(500)).await > 0,
        "Carol hears Dave before the loss"
    );

    speak(&media, &mut ann).await;
    send(
        &media,
        Command::Send {
            participant: ann.id,
            source: MediaSource::Camera,
            external: false,
        },
    );
    let camera = sending(MediaSource::Camera);
    ann.until(&media, WAIT, |e| {
        matches!(e, Event::Offer { sections, .. } if sections.iter().any(|s| s.content == camera))
    })
    .await
    .expect("an offer of a section to send the camera on");
    let camera_mid = ann.mid_of(&camera).unwrap();
    ann.settle(&media).await;
    ann.send_synthetic(&camera_mid, FAST_VIDEO);
    ann.until(&media, WAIT, |e| {
        matches!(
            e,
            Event::Live {
                source: MediaSource::Camera,
                ..
            }
        )
    })
    .await
    .expect("the camera goes live");
    let ann_user = ann.user;
    let carries_ann = |e: &Event| {
        matches!(e, Event::Slots { assignments, .. }
            if assignments.iter().any(|a| a.user == Some(ann_user)))
    };
    if !bob.slots.values().any(|user| *user == Some(ann_user)) {
        bob.until(&media, WAIT, carries_ann)
            .await
            .expect("Bob is given a slot carrying Ann");
    }
    bob.settle(&media).await;
    let slot = bob
        .slots
        .iter()
        .find(|(_, user)| **user == Some(ann_user))
        .map(|(slot, _)| *slot)
        .expect("Bob holds a slot carrying Ann");
    let slot_mid = bob
        .mid_of(&SectionContent::AudioSlot { slot })
        .expect("the slot's section");

    let baseline = resident_mib();
    ann.lose(LOST);
    let loss_ends = tokio::time::Instant::now() + Duration::from_secs(60);
    while ann.lost() < LOST {
        assert!(
            tokio::time::Instant::now() < loss_ends,
            "the loss ends: {} of {LOST} lost",
            ann.lost()
        );
        holds_up_no_one(&media, &mut carol, baseline, "during the loss").await;
    }

    let watched_until = tokio::time::Instant::now() + WATCHED;
    let mut ann_heard_again = false;
    while tokio::time::Instant::now() < watched_until {
        holds_up_no_one(&media, &mut carol, baseline, "after the loss").await;
        ann_heard_again |= bob.drain().iter().any(|p| p.mid == slot_mid);
    }
    assert!(
        ann_heard_again,
        "Ann's audio reaches Bob after the loss, carrying her transport-wide numbers"
    );
}
