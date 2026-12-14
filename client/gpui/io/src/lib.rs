//! What the GPUI client's core is given to reach a deployment with ([`aspen_client_core::net`]'s
//! `Transport`, `Connector`, and `Runtime`). Natively, requests and WebSockets run on a small tokio
//! runtime of their own and hand each answer back to the UI thread, which awaits it.

#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(not(target_family = "wasm"))]
pub use native::Io;
