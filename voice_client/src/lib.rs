//! A client's side of a call without a browser: the call engine the mobile apps run natively,
//! shared by both. It drives the platform's WebRTC through `peer_connection`, an interface the
//! iOS and Android layers implement over Google's WebRTC library, and reaches the network
//! through `transport`, which they implement over URLSession and OkHttp, so TLS trust, proxies,
//! and network changes are the operating system's and no TLS stack runs here. Media itself
//! never passes through the engine: tracks are the platform's, named by opaque ids, and the
//! session descriptions the peer connection is given come from the voice server, the only
//! offerer (`voice_protocol::signal`).
//!
//! - `engine`: the facade the platform layers hold, whose methods are the call's commands and
//!   whose observer reads each snapshot of its `state`. It runs the call on a tokio
//!   current-thread runtime on a thread of its own, or in a browser as a task of the page.
//! - `runtime`: the tasks, timers, and clocks the rest runs on, tokio's or the browser's.
//! - `call`: the state machine, everything the web client's `VoiceCall` decides: joining through
//!   the API server's offer and the candidates nearest first, failures reported, refusals and
//!   timeouts, answering the server's offers, mute, deafen, and hold, sources sent (on the
//!   call's connection, or a share on the capture connection, a second peer connection the
//!   server offers for what is sent from outside the call's own) and videos watched, audio
//!   slots and per-person volume, resuming a dropped socket and rejoining a lost call, and each
//!   `kicked` reason.
//! - `outside`: a sender outside the platform's WebRTC that holds the capture connection
//!   itself and answers its offers, as the desktop's capture helper does.
//! - `sounds`: the call's sounds as cues derived from one snapshot to the next, which the
//!   observer is told to play through the call's own audio path.
//! - `transfers`: the call's files, everything the web client's `FileTransfers` decides: offers
//!   made, withdrawn, expired, and accepted, one peer connection with a data channel per
//!   transfer, the relay's credentials, chunked sending with progress, cancelling, and the
//!   verdict, with the files themselves read and written through `files`, a chunk at a time.
//! - `answer`: what the engine sets in its own answer before applying it: `stereo=1` on a
//!   share's sound, which the platform's WebRTC would otherwise decode in mono.
//! - `signalling`: typed frames over a `Socket`, and the signalling address of a voice server.
//! - `api`: the REST calls a call makes.
//! - `bindings`: the engine as Swift and Kotlin reach it, through UniFFI: what crosses as it
//!   is, what is mirrored at the boundary, and the `Engine` object the apps hold.
//! - `ring`: watching a ring a `call` push described through the deployment's event stream, so
//!   a phone stops ringing when the ring ends anywhere else; `ring_bindings` is it as the apps
//!   reach it. These and `bindings` are the `bindings` feature's, which is on by default and
//!   which a client written in Rust turns off.
//!
//! CallKit and Telecom are not here; `state::CallState` is what they read.

#[cfg(feature = "bindings")]
uniffi::setup_scaffolding!();

pub mod answer;
pub mod api;
#[cfg(feature = "bindings")]
pub mod bindings;
pub mod call;
pub mod engine;
pub mod files;
pub mod outside;
pub mod peer_connection;
#[cfg(feature = "bindings")]
pub mod ring;
#[cfg(feature = "bindings")]
pub mod ring_bindings;
mod runtime;
pub mod signalling;
pub mod sounds;
pub mod state;
pub mod transfers;
pub mod transport;
