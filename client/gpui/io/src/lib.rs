//! What the GPUI client's core is given to reach a deployment with ([`aspen_client_core::net`]'s
//! `Transport`, `Connector`, and `Runtime`). Natively, requests and WebSockets run on a small tokio
//! runtime of their own and hand each answer back to the UI thread, which awaits it; on the web
//! they are the browser's `fetch`, `WebSocket`, and timers.

mod age;
pub mod call;
#[cfg(not(target_family = "wasm"))]
pub mod kept_media;
#[cfg(not(target_family = "wasm"))]
mod loopback;
#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(not(target_family = "wasm"))]
pub use native::Io;
#[cfg(not(target_family = "wasm"))]
pub mod native_profile;
#[cfg(not(target_family = "wasm"))]
mod ranges;
#[cfg(target_family = "wasm")]
mod web;
#[cfg(target_family = "wasm")]
pub use web::{
    Io, decode_picture, font_files, hang_up, own_file, unpack_font, user_agent, work_at,
};

/// The most of an answer's body that is read; past it the request fails. Nothing the API answers
/// comes near it, so only a broken or hostile server is cut off.
const MAX_ANSWER_BYTES: usize = 32 << 20;

/// Why a file could not be saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveFailure {
    /// Storage gave no answer, or would not let the app read it: a browser is refused a read
    /// across origins that storage sends no `Access-Control-Allow-Origin` for.
    Unreadable,
    /// Storage answered with this status.
    Refused(u16),
    /// What was read could not be written where it was to go, for this reason.
    Unwritten(String),
}

/// Why a file fetched from outside any deployment ([`Io::download`]) was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadFailure {
    /// The server gave no answer, or broke off, for this reason.
    Unanswered(String),
    /// The server answered with this status.
    Refused(u16),
    /// The answer ran past the most it may be.
    TooLong,
}

/// What the app keeps between runs, as this platform keeps it.
pub struct Profile {
    /// What is no secret: the server last signed in to, device credentials.
    pub storage: std::rc::Rc<dyn aspen_client_core::net::Storage>,
    /// Where saved sign-ins are kept encrypted by the system, opened before any client is made.
    /// `None` in a browser tab, which has no key of the system's and keeps them in `storage`.
    pub vault: Option<std::rc::Rc<dyn aspen_client_core::net::VaultBackend>>,
    /// The origin of the page the app runs in, in a browser tab: the one deployment it signs in
    /// to, since its code is that deployment's.
    pub page_origin: Option<String>,
}
