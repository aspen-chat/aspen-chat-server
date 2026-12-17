//! Calls: joining a voice channel's call, and what is drawn of it. The call itself is
//! `voice_client`'s engine, the one the phones run, given the desktop's network
//! (`aspen_client_io::call`) and WebRTC (`aspen_client_webrtc`); the views draw each snapshot of
//! its state. Who is in each channel's call is the store's, from the event stream, and drawn on
//! every build (`participants`, `screen`); joining, the call bar, and a person's volume are the
//! builds with calls (`cfg(calls)`, the desktops, which `build.rs` sets).

#[cfg(calls)]
pub mod bar;
#[cfg(calls)]
pub mod capture;
#[cfg(calls)]
pub mod devices;
#[cfg(calls)]
pub mod ended;
#[cfg(calls)]
pub mod engine;
#[cfg(calls)]
pub mod files;
#[cfg(calls)]
pub mod full_screen;
#[cfg(calls)]
mod game;
#[cfg(calls)]
mod links;
#[cfg(calls)]
pub mod live;
#[cfg(calls)]
mod menu;
pub mod muted_list;
pub mod participants;
pub mod rings;
pub mod screen;
#[cfg(calls)]
mod sounds;
#[cfg(calls)]
pub mod source_picker;
#[cfg(calls)]
pub mod video;

/// What the calls this build makes differ in (the TypeScript client's `Call.hasAudioDeviceChoice`
/// and `Call.hasInputVolume`), which whatever offers one of them reads rather than asking which
/// platform runs. The call engine is the desktops' alone (`cfg(calls)`), whose WebRTC lists and
/// opens devices by id and sets how loud the microphone is sent; a build without it makes no calls
/// and offers none of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// The user can start, ring, and join calls.
    pub calls: bool,
    /// The microphone and the speakers are chosen from the devices listed.
    pub audio_device_choice: bool,
    /// How loud the microphone is sent can be set.
    pub input_volume: bool,
}

/// This build's calls' [`Capabilities`].
pub const CAPABILITIES: Capabilities = Capabilities {
    calls: cfg!(calls),
    audio_device_choice: cfg!(calls),
    input_volume: cfg!(calls),
};

/// Whether the user may join `channel`'s call, as Join voice in it decides; joining otherwise is
/// refused by the server, so neither the channel's Join nor pressing it in the list offers it.
#[cfg(calls)]
pub fn may_join(sync: &aspen_client_core::sync::Sync, channel: aspen_wire::ChannelId) -> bool {
    sync.store()
        .channel_access(channel)
        .contains(aspen_wire::permissions::Permissions::JOIN_VOICE)
}

/// A voice channel's own items at the head of its menu (`ChannelMenu.tsx`): Leave while the user
/// is in its call or joining it, or else, where they may join, Join the call and Join muted,
/// each of which opens the channel as pressing it does.
#[cfg(calls)]
pub fn voice_channel_items(
    popup: gpui_kit::component::menu::PopupMenu,
    sync: &aspen_client_core::sync::Sync,
    calls: &gpui_kit::Entity<live::Calls>,
    home: &gpui_kit::WeakEntity<crate::home::Home>,
    channel: aspen_wire::ChannelId,
    cx: &gpui_kit::App,
) -> gpui_kit::component::menu::PopupMenu {
    use crate::icons::Icon;
    use aspen_client_core::i18n::tr;
    use gpui_kit::component::menu::PopupMenuItem;
    use voice_client::state::CallStatus;
    let held = calls.read(cx);
    let in_call = held.channel() == Some(channel)
        && match held.state().status {
            CallStatus::Joining | CallStatus::Connected | CallStatus::Rejoining => true,
            CallStatus::Idle | CallStatus::Failed => false,
        };
    if in_call {
        let calls = calls.clone();
        return popup.item(
            PopupMenuItem::new(tr::voice::leave())
                .icon(Icon::PhoneDisconnect)
                .on_click(move |_, _, cx| calls.update(cx, |calls, cx| calls.leave(cx))),
        );
    }
    if !may_join(sync, channel) {
        return popup;
    }
    let join = |muted: bool| {
        let home = home.clone();
        move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
            home.update(cx, |home, cx| home.join_call(channel, muted, window, cx))
                .ok();
        }
    };
    popup
        .item(
            PopupMenuItem::new(tr::voice::join_call())
                .icon(Icon::Phone)
                .on_click(join(false)),
        )
        .item(
            PopupMenuItem::new(tr::context_menu::join_muted())
                .icon(Icon::MicrophoneSlash)
                .on_click(join(true)),
        )
}
