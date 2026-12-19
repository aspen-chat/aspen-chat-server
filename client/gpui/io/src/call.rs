//! What the call engine (`voice_client`) is given of the platform besides WebRTC: its HTTP and
//! WebSockets (`voice_client::transport`), the files a transfer reads and writes
//! (`voice_client::files`), both the platform's own (`native`, `web`), and the session it acts as,
//! asked of the account's `Client` on the UI thread.

#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(target_family = "wasm")]
mod web;

#[cfg(not(target_family = "wasm"))]
pub use native::{CallFiles, CallNetwork};
#[cfg(target_family = "wasm")]
pub use web::{CallFiles, CallNetwork, CallPlace, HeldFile, OfferedFile};

use aspen_client_core::net::Client;
use async_trait::async_trait;
use futures::channel::{mpsc, oneshot};
use futures::future::LocalBoxFuture;
use futures::{FutureExt, StreamExt};
use std::sync::Arc;
use voice_client::api::Credentials;

/// The session a call acts as, asked of the account's `Client`, which lives on the UI thread.
pub struct CallCredentials {
    asks: mpsc::UnboundedSender<Ask>,
}

struct Ask {
    /// The token the API server refused, when it did.
    rejected: Option<String>,
    answer: oneshot::Sender<Option<String>>,
}

impl CallCredentials {
    /// The credentials, and the work that answers them, which the caller runs on the thread
    /// `client` lives on; it ends once the credentials are dropped.
    pub fn new(client: Client) -> (Arc<CallCredentials>, LocalBoxFuture<'static, ()>) {
        let (asks, mut asked) = mpsc::unbounded::<Ask>();
        let answering = async move {
            while let Some(Ask { rejected, answer }) = asked.next().await {
                let held = client.session().map(|session| session.session_token);
                // A token other than the one refused has been refreshed since it was sent.
                let force_refresh = rejected.is_some() && held == rejected;
                let token = client.fresh_session_token(force_refresh).await;
                let _ = answer.send(token);
            }
        }
        .boxed_local();
        (Arc::new(CallCredentials { asks }), answering)
    }

    async fn ask(&self, rejected: Option<String>) -> Option<String> {
        let (answer, answered) = oneshot::channel();
        self.asks.unbounded_send(Ask { rejected, answer }).ok()?;
        answered.await.ok().flatten()
    }
}

#[async_trait]
impl Credentials for CallCredentials {
    async fn session_token(&self) -> Option<String> {
        self.ask(None).await
    }

    async fn renewed_session_token(&self, rejected: String) -> Option<String> {
        self.ask(Some(rejected)).await
    }
}
