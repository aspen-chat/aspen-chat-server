//! Where a connection's credentials and ids come from: the crypto provider's generator, which
//! the first `Rtc` built installs for the whole process, with nothing to fall back on. The
//! generator is process-wide, so this file, a process of its own, holds one test.

mod common;

use common::{media, send};
use std::panic::catch_unwind;
use std::time::Duration;
use str0m::IceCreds;
use tokio::sync::mpsc;
use uuid::Uuid;
use voice_media::{CallId, Command, Event, ParticipantId};
use voice_protocol::signal::ConnectionKind;

#[tokio::test]
async fn connections_draw_from_the_crypto_provider_and_nothing_else() {
    // Before any connection no generator is installed, and a draw gives no value at all.
    assert!(
        catch_unwind(IceCreds::new).is_err(),
        "credentials drawn before any connection is made"
    );

    let media = media(1);
    let (events_tx, mut events) = mpsc::unbounded_channel();
    send(
        &media,
        Command::Join {
            call: CallId(Uuid::now_v7()),
            participant: ParticipantId(1),
            user: Uuid::now_v7(),
            events: events_tx,
        },
    );
    let offered = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = events.recv().await {
            match event {
                Event::Offer {
                    connection: ConnectionKind::Call,
                    ..
                } => return true,
                Event::Failed { reason, .. } => panic!("the connection failed: {reason:?}"),
                _ => {}
            }
        }
        false
    })
    .await;
    assert_eq!(offered, Ok(true), "the connection is made and offers");

    let (first, second) = (IceCreds::new(), IceCreds::new());
    assert_ne!(first.pass, second.pass);
}
