//! A sender outside the platform's WebRTC that holds the capture connection itself, as the
//! desktop's capture helper does (`client/packages/desktop/native/capture`, a str0m peer of its
//! own): the engine hands it every offer of that connection, the first starting its capture,
//! and sends the voice server each answer it gives, until the capture connection is let go. It
//! is the TypeScript client's `ExternalSender` (`packages/protocol/src/voiceMedia.ts`).

use async_trait::async_trait;
use std::sync::Arc;
use voice_protocol::signal::Section;

/// An offer of the capture connection, as the voice server made it.
#[derive(Clone, Debug, PartialEq)]
pub struct CaptureOffer {
    pub revision: u64,
    pub sdp: String,
    /// What each media section carries: one `sending` section per source sent.
    pub sections: Vec<Section>,
}

#[async_trait]
pub trait OutsideSender: Send + Sync {
    /// Answers an offer of the capture connection with its answer's SDP; the first offer starts
    /// the capture. A failure is said in the sender's own words.
    async fn answer(&self, offer: CaptureOffer) -> Result<String, String>;
    /// Ends the capture and its connection. Called once, as the engine lets the capture
    /// connection go, whether or not an offer was ever answered.
    fn stop(&self);
}

/// An [`OutsideSender`] as a command carries it, known by the sender it holds: two are equal
/// only when they hold the same one.
#[derive(Clone)]
pub struct Outside(pub Arc<dyn OutsideSender>);

impl PartialEq for Outside {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(&self.0), Arc::as_ptr(&other.0))
    }
}

impl std::fmt::Debug for Outside {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Outside")
    }
}
