//! What a program driving the app needs and a person does not: opening a channel by its id, and
//! reading how far the open conversation is loaded and scrolled, and what the pictures kept take.
//! Built only with the `automation` feature, for `aspen-desktop`'s `memory` example, which reads
//! the app's memory as it goes through channels. Everything else it does, it does as a person
//! would, through the window's input.

use crate::Root;
use crate::media::Media;
use aspen_wire::ChannelId;
use gpui_kit::*;

/// Where the open channel's conversation stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConversationState {
    /// The list of messages in the window, where a wheel over it scrolls it.
    pub viewport: Bounds<Pixels>,
    /// How many messages the list holds.
    pub held: usize,
    /// Whether the deployment has messages older than those held.
    pub has_older: bool,
    /// Whether the newest held is the channel's newest.
    pub at_latest: bool,
    /// Whether a page of messages is being read.
    pub loading: bool,
    /// Whether the list shows the top of its first message.
    pub at_top: bool,
    /// Whether the list shows the end of its last message.
    pub at_bottom: bool,
}

/// What the app's pictures take, decoded ([`Media`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PicturesKept {
    /// Pictures decoded and kept.
    pub ready: usize,
    /// Pictures being read or decoded.
    pub reading: usize,
    /// What the kept pictures' frames take, their blurred stand-ins' included, in bytes.
    pub bytes: usize,
}

impl Root {
    /// Opens `channel` in its community, as choosing it in the channel list would. `false` when
    /// no deployment is signed in to, or the channel is not one of a community the caller holds.
    pub fn open_channel(
        &mut self,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.signed_in_home() {
            Some(home) => home.update(cx, |home, cx| {
                home.open_community_channel(channel, window, cx)
            }),
            None => false,
        }
    }

    /// The open channel's conversation; `None` while none is open.
    pub fn conversation_state(&self, cx: &App) -> Option<ConversationState> {
        let home = self.signed_in_home()?.read(cx);
        Some(home.conversation()?.read(cx).state())
    }

    /// What the pictures read so far take; `None` before any deployment is signed in to, since
    /// pictures are read from one.
    pub fn pictures_kept(&self, cx: &App) -> Option<PicturesKept> {
        cx.has_global::<Media>().then(|| Media::global(cx).kept())
    }
}
