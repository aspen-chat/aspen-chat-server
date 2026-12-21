//! The web build's page address, which follows what is shown as the TypeScript client's router has
//! it: each move of the reader's own adds an entry to the browser's history, so its Back returns
//! to where they were, and what the app settles by itself (the channel a community opens at, a
//! linked message scrolled on from) takes the place of the entry it stands on. Off the web there is
//! no browser to keep the history, so [`History`] does, for the platform's back gesture.

#[cfg(not(target_family = "wasm"))]
mod history;

#[cfg(not(target_family = "wasm"))]
pub(crate) use history::History;

use aspen_client_core::route::Destination;

/// What the address is to become.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Stay,
    /// In place of the entry the page is on.
    Replace,
    /// As an entry after it.
    Add,
}

/// The address as it was last put or come back to.
#[derive(Default)]
pub(crate) struct PageAddress {
    path: Option<String>,
    /// The screen it was put for; `None` for a page shown in place of the screen, and for an
    /// address the browser moved to.
    shown: Option<Destination>,
}

impl PageAddress {
    /// Follows to `path`, where `shown` is now, answering how the browser's history is to.
    /// `settled` is whether the app, not its reader, moved there.
    pub(crate) fn follow(&mut self, path: &str, shown: Option<Destination>, settled: bool) -> Step {
        if self.path.as_deref() == Some(path) {
            self.shown = shown;
            return Step::Stay;
        }
        let settles = settled
            || self.path.is_none()
            || matches!((&self.shown, &shown), (Some(from), Some(to)) if from.settles_as(to));
        self.path = Some(path.to_owned());
        self.shown = shown;
        if settles { Step::Replace } else { Step::Add }
    }

    /// The page is at `path` already: the browser's Back or Forward, or the platform's back,
    /// moved it there, or it was opened at it.
    pub(crate) fn moved(&mut self, path: String) {
        self.path = Some(path);
        self.shown = None;
    }

    pub(crate) fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::{ChannelId, CommunityId, MessageId};
    use uuid::Uuid;

    fn channel(message: Option<u128>, thread: Option<u128>) -> Destination {
        Destination::Channel {
            community: Some(CommunityId(Uuid::from_u128(1))),
            channel: ChannelId(Uuid::from_u128(2)),
            message: message.map(|id| MessageId(Uuid::from_u128(id))),
            thread: thread.map(|id| ChannelId(Uuid::from_u128(id))),
        }
    }

    fn started(starter: u128) -> Destination {
        Destination::StarterThread {
            community: Some(CommunityId(Uuid::from_u128(1))),
            channel: ChannelId(Uuid::from_u128(2)),
            starter: MessageId(Uuid::from_u128(starter)),
        }
    }

    /// The steps of showing each of `shown` after the last, none of them settled.
    fn steps(shown: &[(&str, Destination)]) -> Vec<Step> {
        let mut address = PageAddress::default();
        shown
            .iter()
            .map(|(path, to)| address.follow(path, Some(to.clone()), false))
            .collect()
    }

    #[test]
    fn a_readers_move_adds_an_entry_and_the_pages_first_screen_none() {
        assert_eq!(
            steps(&[
                ("/", Destination::Home),
                ("/channel", channel(None, None)),
                ("/channel", channel(None, None)),
                ("/saved", Destination::Saved),
            ]),
            [Step::Replace, Step::Add, Step::Stay, Step::Add]
        );
    }

    #[test]
    fn what_the_app_settles_takes_the_entrys_place() {
        let mut address = PageAddress::default();
        address.follow("/community", None, false);
        assert_eq!(
            address.follow("/channel", Some(channel(None, None)), true),
            Step::Replace
        );
    }

    #[test]
    fn a_linked_message_let_go_and_a_thread_begun_take_the_entrys_place() {
        assert_eq!(
            steps(&[
                ("/saved", Destination::Saved),
                ("/linked", channel(Some(3), None)),
                ("/channel", channel(None, None)),
                ("/start", started(3)),
                ("/thread", channel(None, Some(4))),
                ("/channel", channel(None, None)),
            ]),
            [
                Step::Replace,
                Step::Add,
                Step::Replace,
                Step::Add,
                Step::Replace,
                Step::Add
            ]
        );
    }

    #[test]
    fn coming_back_stays_on_the_entry_come_back_to() {
        let mut address = PageAddress::default();
        address.follow("/channel", Some(channel(None, None)), false);
        address.follow("/saved", Some(Destination::Saved), false);
        address.moved("/channel".to_owned());
        assert_eq!(
            address.follow("/channel", Some(channel(None, None)), true),
            Step::Stay
        );
        assert_eq!(
            address.follow("/saved", Some(Destination::Saved), false),
            Step::Add
        );
    }
}
