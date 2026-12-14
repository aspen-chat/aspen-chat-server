//! What the GPUI client's core is given to reach a deployment with ([`aspen_client_core::net`]'s
//! `Transport`, `Connector`, and `Runtime`). Natively, requests and WebSockets run on a small tokio
//! runtime of their own and hand each answer back to the UI thread, which awaits it; on the web
//! they are the browser's `fetch`, `WebSocket`, and timers.

#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(not(target_family = "wasm"))]
pub use native::Io;
#[cfg(target_family = "wasm")]
mod web;
#[cfg(target_family = "wasm")]
pub use web::Io;

/// The most of an answer's body that is read; past it the request fails. Nothing the API answers
/// comes near it, so only a broken or hostile server is cut off.
const MAX_ANSWER_BYTES: usize = 32 << 20;
