//! Calls: joining a voice channel's call, and what is drawn of it. The call itself is
//! `voice_client`'s engine, the one the phones run, given the desktop's network
//! (`aspen_client_io::call`) and WebRTC (`aspen_client_webrtc`); the views draw each snapshot of
//! its state. Builds without calls (the web, phones) draw a voice channel's header alone.

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
pub mod engine;
