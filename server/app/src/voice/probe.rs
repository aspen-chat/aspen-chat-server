//! Asking a voice server over NATS whether it is there, when a client says it could not reach
//! it. A server that misses [`PROBES`] probes is found lost: it is not offered, and its calls
//! are ended, until it reports again (`voice_server.lost_at_report`, read by
//! `servers::reporting`). Every check of one server this API server makes while a probe of it
//! is out waits on that probe rather than sending its own, so the people of a dead server's
//! call rejoining together cost each API server one probe.

use crate::VoiceServerId;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::OnceCell;
use tracing::warn;

/// How many probes a server must miss to be found lost, and how long each waits for its
/// answer, which is also the time between their starts. A server that is gone has no
/// subscription, which NATS says at once, so finding it lost takes about one wait; one that
/// hangs takes about two.
const PROBES: u32 = 2;
const PROBE_WAIT: Duration = Duration::from_secs(1);

/// What a probe found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Probed {
    /// The server answered: it is there, however a client fared reaching it.
    Answered,
    /// Every probe went unanswered, NATS being reached: the server is lost.
    Unanswered,
    /// A probe could not be sent (this server's NATS is unreachable, say), which says nothing
    /// of the voice server.
    Unknown,
}

/// The probes this API server has out, by voice server, each shared by every check of its
/// server that starts while it is out. Holds at most one entry per registered server.
#[derive(Default)]
pub struct Probes(Mutex<HashMap<VoiceServerId, Arc<OnceCell<Probed>>>>);

/// Probes `server`, or waits on the probe of it already out.
pub(super) async fn probe(bus: &aspen_bus::Bus, probes: &Probes, server: VoiceServerId) -> Probed {
    let shared = Arc::clone(
        probes
            .0
            .lock()
            .expect("probes lock")
            .entry(server)
            .or_default(),
    );
    let probed = *shared.get_or_init(|| ask(bus, server)).await;
    let mut out = probes.0.lock().expect("probes lock");
    if out
        .get(&server)
        .is_some_and(|held| Arc::ptr_eq(held, &shared))
    {
        out.remove(&server);
    }
    probed
}

async fn ask(bus: &aspen_bus::Bus, server: VoiceServerId) -> Probed {
    let subject = voice_protocol::control::probe_subject(server.0);
    for sent in 1..=PROBES {
        let started = tokio::time::Instant::now();
        match bus
            .request_within(subject.clone(), bytes::Bytes::new(), PROBE_WAIT)
            .await
        {
            Ok(_) => return Probed::Answered,
            Err(aspen_bus::Error::NoAnswer(_)) => {}
            Err(
                e @ (aspen_bus::Error::NoSuchStream(_)
                | aspen_bus::Error::NoRoom(_)
                | aspen_bus::Error::ConsumerEnded(_)
                | aspen_bus::Error::Unavailable(_)
                | aspen_bus::Error::Failed { .. }),
            ) => {
                warn!(
                    server = server.0.to_string(),
                    error = e.to_string(),
                    "could not probe a voice server a client could not reach"
                );
                return Probed::Unknown;
            }
        }
        if sent < PROBES {
            tokio::time::sleep_until(started + PROBE_WAIT).await;
        }
    }
    Probed::Unanswered
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    fn memory() -> aspen_bus::Bus {
        aspen_bus::Bus::Memory(aspen_bus::Memory::new(None))
    }

    #[tokio::test]
    async fn a_server_that_answers_is_there() {
        let bus = memory();
        let server = VoiceServerId::new();
        let mut asked = bus
            .subscribe(voice_protocol::control::probe_subject(server.0))
            .await
            .unwrap();
        let answerer = bus.clone();
        tokio::spawn(async move {
            while let Some(probe) = asked.next().await {
                let _ = answerer
                    .publish(probe.reply.unwrap(), bytes::Bytes::new())
                    .await;
            }
        });
        assert_eq!(
            probe(&bus, &Probes::default(), server).await,
            Probed::Answered
        );
    }

    /// A server with no subscription is lost after its probes, and checks made at once share
    /// one probe: the subject is asked twice, not twice per check.
    #[tokio::test(start_paused = true)]
    async fn a_silent_server_is_lost_after_two_probes_shared_by_every_check() {
        let bus = memory();
        let server = VoiceServerId::new();
        let mut heard = bus
            .subscribe(voice_protocol::control::probe_subject(server.0))
            .await
            .unwrap();
        let probes = Probes::default();
        let started = tokio::time::Instant::now();
        let (a, b, c) = tokio::join!(
            probe(&bus, &probes, server),
            probe(&bus, &probes, server),
            probe(&bus, &probes, server),
        );
        assert_eq!(
            (a, b, c),
            (Probed::Unanswered, Probed::Unanswered, Probed::Unanswered)
        );
        assert!(started.elapsed() >= PROBE_WAIT * PROBES);
        let mut sent = 0;
        while tokio::time::timeout(Duration::from_millis(1), heard.next())
            .await
            .is_ok()
        {
            sent += 1;
        }
        assert_eq!(sent, PROBES);
        assert!(probes.0.lock().unwrap().is_empty());
    }
}
