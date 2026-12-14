//! Rate limiting pieces the API server and the voice servers share: how a limit is written in
//! their configuration files, the GCRA arithmetic it becomes, where a client's address comes
//! from behind trusted reverse proxies, an in-process limiter for a server whose clients'
//! state lives in that one process, and the puzzle a device credential is earned with
//! (`puzzle`).
//!
//! Every limit is GCRA (the generic cell rate algorithm), a token bucket kept as one timestamp:
//! the theoretical arrival time `tat`, the moment the bucket would be empty again. A request at
//! `now` is allowed when `tat - tolerance <= now`, and moves `tat` to `max(tat, now) + emission`.
//! `emission` is the spacing of requests at the sustained rate and `tolerance` the credit that
//! lets `burst` of them come back to back.
//!
//! A client of the API needs only the puzzle: without the default feature `rates`, this crate is
//! the puzzle alone, and builds for any target (the GPUI client's web build among them).

pub mod puzzle;
#[cfg(feature = "rates")]
mod rates;
#[cfg(feature = "rates")]
pub use rates::*;
#[cfg(feature = "rates")]
pub mod suspension;
