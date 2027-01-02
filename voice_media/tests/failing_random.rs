//! A crypto provider whose generator fails: a connection cannot be made, and its participant is
//! told so. The generator is process-wide, so this file, a process of its own, holds one test.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use str0m::crypto::{CryptoError, CryptoProvider, SecureRandom, from_feature_flags};
use tokio::sync::mpsc;
use uuid::Uuid;
use voice_media::{
    CallId, Command, Event, Failure, Media, MediaAddress, MediaConfig, ParticipantId,
};
use voice_protocol::signal::ConnectionKind;

/// Fails its first draw, then draws as the feature flags' provider does.
#[derive(Debug)]
struct FailsOnce {
    failed: AtomicBool,
}

impl SecureRandom for FailsOnce {
    fn fill(&self, buf: &mut [u8]) -> Result<(), CryptoError> {
        if !self.failed.swap(true, Ordering::SeqCst) {
            return Err(CryptoError::Other("no random bytes".into()));
        }
        from_feature_flags()
            .secure_random
            .expect("the feature flags' provider has a generator")
            .fill(buf)
    }
}

static FAILS_ONCE: FailsOnce = FailsOnce {
    failed: AtomicBool::new(false),
};

async fn next_event(events: &mut mpsc::UnboundedReceiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(10), events.recv())
        .await
        .expect("an event in time")
        .expect("an event")
}

async fn census_of(media: &Media, index: usize) -> voice_media::Census {
    let (reply, census) = tokio::sync::oneshot::channel();
    assert!(media.send(index, Command::Census { reply }));
    tokio::time::timeout(Duration::from_secs(1), census)
        .await
        .expect("the thread answers")
        .expect("a census")
}

/// The participant hears `Failure::Internal`, and the thread holds nothing of it, counts it
/// nowhere, and goes on: the same participant joining again is seated as anyone new is.
#[tokio::test]
async fn a_connection_that_cannot_be_made_fails_its_participant_alone() {
    // Installed before `Media::start` installs its own, which then changes nothing.
    CryptoProvider {
        secure_random: Some(&FAILS_ONCE),
        ..from_feature_flags()
    }
    .install_process_default();
    // Two threads, so that where the next call goes shows what the first is counted as.
    let media = Media::start(MediaConfig {
        addresses: vec![MediaAddress {
            ip: "127.0.0.1".parse().unwrap(),
            announced: None,
        }],
        first_port: 0,
        threads: 2,
        audio_slots: 1,
        max_watched_video: 25,
    })
    .expect("media threads start");
    let index = media.assign();
    let (events_tx, mut events) = mpsc::unbounded_channel();
    let participant = ParticipantId(1);
    let (call, user) = (CallId(Uuid::now_v7()), Uuid::now_v7());
    let join = || Command::Join {
        call,
        participant,
        user,
        events: events_tx.clone(),
    };
    assert!(media.send(index, join()));
    let event = next_event(&mut events).await;
    assert!(
        matches!(
            event,
            Event::Failed {
                participant: p,
                connection: ConnectionKind::Call,
                reason: Failure::Internal,
            } if p == participant
        ),
        "{event:?}"
    );

    let census = census_of(&media, index).await;
    assert_eq!(
        (census.participants, census.connections, census.calls),
        (0, 0, 0)
    );
    assert_eq!(
        media.assign(),
        index,
        "the failed participant counts on no thread"
    );

    assert!(media.send(index, join()));
    loop {
        match next_event(&mut events).await {
            Event::Offer {
                participant: p,
                connection: ConnectionKind::Call,
                ..
            } if p == participant => break,
            Event::Failed { reason, .. } => panic!("joining again failed: {reason:?}"),
            _ => {}
        }
    }
    let census = census_of(&media, index).await;
    assert_eq!(
        (census.participants, census.connections, census.calls),
        (1, 1, 1)
    );
}
