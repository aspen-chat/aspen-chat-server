//! Calls: joining a voice channel's call, and what is drawn of it. The call itself is
//! `voice_client`'s engine, the one the phones run, given the desktop's network
//! (`aspen_client_io::call`) and WebRTC (`aspen_client_webrtc`); the views draw each snapshot of
//! its state. Who is in each channel's call is the store's, from the event stream, and drawn on
//! every build (`participants`, `screen`); joining, the call bar, and a person's volume are the
//! builds with calls (`cfg(calls)`, the desktops, which `build.rs` sets).

#[cfg(calls)]
pub mod bar;
#[cfg(calls)]
pub mod devices;
#[cfg(calls)]
pub mod ended;
#[cfg(calls)]
pub mod engine;
#[cfg(calls)]
pub mod live;
#[cfg(calls)]
mod menu;
pub mod participants;
pub mod screen;
#[cfg(calls)]
mod sounds;
#[cfg(calls)]
pub mod video;

/// Whether the user may join `channel`'s call, as Join voice in it decides; joining otherwise is
/// refused by the server, so neither the channel's Join nor pressing it in the list offers it.
#[cfg(calls)]
pub fn may_join(sync: &aspen_client_core::sync::Sync, channel: aspen_wire::ChannelId) -> bool {
    sync.store()
        .channel_access(channel)
        .contains(aspen_wire::permissions::Permissions::JOIN_VOICE)
}
