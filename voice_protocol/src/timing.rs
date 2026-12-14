//! How long a client's call engine waits at each step of joining, resuming, and recovering a
//! call, written once for both engines: the phones' (`voice_client`) reads [`CALL_TIMING`], and
//! the web client's (`VoiceCall`) is generated from the copy `voice_signal_schema.json` carries
//! under [`SCHEMA_KEY`].

use serde::Serialize;

/// Where `voice_signal_schema.json` carries [`CALL_TIMING`], at its root.
pub const SCHEMA_KEY: &str = "x-callTiming";

/// The waits of a call engine. Durations are in milliseconds unless their names say seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallTiming {
    /// How long a candidate has to accept the socket and answer `identify` or `resume` with
    /// `ready`.
    pub ready_timeout_ms: u64,
    /// How long a candidate has to answer `GET /health` when the candidates are ranked.
    pub ping_timeout_ms: u64,
    /// How long the peer connection has to connect once the server has sent `ready`. The server
    /// gives up after thirty seconds of its own; a client that gives up sooner tries the next
    /// candidate while the user still waits.
    pub connect_timeout_ms: u64,
    /// How often a connection lost mid-call asks for an ICE restart until it connects again.
    /// Eight restarts in [`CallTiming::ice_recovery_limit_ms`] stay within the voice server's
    /// limit on `restartIce`.
    pub ice_restart_interval_ms: u64,
    /// How long a connection may stay lost before the call is joined again.
    pub ice_recovery_limit_ms: u64,
    /// The most a lost call waits, at random, before asking to join again, so the people of
    /// one call do not all ask in the same instant.
    pub rejoin_delay_max_ms: u64,
    /// The most a resume that did not reach the server waits, at random, before trying again.
    /// Resumes are tried until the next could not finish within
    /// [`CallTiming::resume_grace_seconds`].
    pub resume_delay_max_ms: u64,
    /// How long the voice server keeps a participant whose socket closed without `leave`
    /// ([`crate::signal::RESUME_GRACE_SECONDS`]).
    pub resume_grace_seconds: u64,
    /// A client whose rejoin could not reach the server it named, offered again because the
    /// API server found it answering, waits the offer's `offerSilenceSeconds` and, on top, up to
    /// this fraction of it more, at random, before asking once more, so the people of one call
    /// spread out. It waits so once a rejoin; the next such failure ends it.
    pub offer_silence_jitter: f64,
    /// The `offerSilenceSeconds` a client assumes of a deployment whose join offers do not say:
    /// the API server's default.
    pub default_offer_silence_seconds: u64,
}

pub const CALL_TIMING: CallTiming = CallTiming {
    ready_timeout_ms: 6_000,
    ping_timeout_ms: 3_000,
    connect_timeout_ms: 15_000,
    ice_restart_interval_ms: 4_000,
    ice_recovery_limit_ms: 30_000,
    rejoin_delay_max_ms: 1_000,
    resume_delay_max_ms: 1_000,
    resume_grace_seconds: crate::signal::RESUME_GRACE_SECONDS,
    offer_silence_jitter: 0.25,
    default_offer_silence_seconds: 60,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Eight ICE restarts fit within the recovery limit, which the voice server's limit on
    /// `restartIce` allows, and every resume pause leaves room for its `ready` within the grace.
    #[test]
    fn the_waits_fit_the_limits_they_serve() {
        const {
            assert!(CALL_TIMING.ice_recovery_limit_ms / CALL_TIMING.ice_restart_interval_ms <= 8);
            assert!(
                CALL_TIMING.resume_delay_max_ms + CALL_TIMING.ready_timeout_ms
                    < CALL_TIMING.resume_grace_seconds * 1_000
            );
        }
        assert!((0.0..1.0).contains(&CALL_TIMING.offer_silence_jitter));
    }
}
