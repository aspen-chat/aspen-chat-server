//! Where the "New Messages" line goes in an open channel, as the TypeScript client's
//! `newMessagesLine.ts` places it: under the message the channel had been read up to when it was
//! opened, kept there while it stays open though reading moves the position at once, or nowhere
//! when nothing was unread then. Marking the channel unread while it is open moves the line to
//! the new position, and the reader's own post ends it.

use crate::store::{MessageWindow, RecordStore};
use aspen_wire::{ChannelId, MessageId};

/// Where the line is drawn in a window of messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineAt {
    /// Above the window's first message: everything in the channel is new.
    Top,
    /// Under the message at this index of the window.
    Under(usize),
}

/// Where the line goes in `window` when the channel was read up to `after`: under the last
/// message at or before it. `None` for no line in this window: nothing was unread, nothing after
/// `after` is loaded, or the line belongs above what is loaded.
pub fn line_at(window: &MessageWindow, after: Option<MessageId>) -> Option<LineAt> {
    let after = after?;
    let read = window.ids.partition_point(|id| *id <= after);
    if read == window.ids.len() {
        return None;
    }
    match read {
        0 if window.has_older => None,
        0 => Some(LineAt::Top),
        read => Some(LineAt::Under(read - 1)),
    }
}

/// What the line follows in the store, read afresh on each change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    /// The channel's read position and newest message; `None` until its read state is known.
    pub read: Option<(MessageId, Option<MessageId>)>,
    /// Whether the reader marked the channel unread since opening it (`RecordStore::unread_held`).
    pub held: bool,
    /// The newest message of the window, and whether the reader sent it.
    pub newest: Option<(MessageId, bool)>,
}

impl Reading {
    pub fn of(store: &RecordStore, channel: ChannelId) -> Reading {
        let me = store.my_user_id();
        Reading {
            read: store
                .read_state(channel)
                .map(|state| (state.last_read, state.last_message)),
            held: store.unread_held(channel),
            newest: store
                .messages(channel)
                .and_then(|window| window.ids.last())
                .map(|newest| {
                    let mine = store
                        .message(*newest)
                        .is_some_and(|message| Some(message.author) == me);
                    (*newest, mine)
                }),
        }
    }
}

/// The line of one open channel; a channel opened again starts a new one.
#[derive(Debug, Default)]
pub struct NewMessagesLine {
    /// The message the line goes under: unset until the read state is known, then `None` for no
    /// line.
    after: Option<Option<MessageId>>,
    /// The window's newest message when last followed, to tell a post from a load; unset before
    /// the first.
    newest: Option<Option<MessageId>>,
}

impl NewMessagesLine {
    /// Takes in what changed, returning the message the line goes under.
    pub fn follow(&mut self, reading: Reading) -> Option<MessageId> {
        if let (None, Some((last_read, last_message))) = (self.after, reading.read) {
            let unread = last_message.is_some_and(|last| last > last_read);
            self.after = Some(unread.then_some(last_read));
        }
        if reading.held
            && let (Some(after), Some((last_read, _))) = (self.after, reading.read)
            && after != Some(last_read)
        {
            self.after = Some(Some(last_read));
        }
        // Posting ends the line: what came before the reader's own message is read. Only a
        // message arriving while the channel is open counts, since one of the reader's own may
        // already be the newest when it is marked unread, and the line then stays above it.
        let newest = reading.newest.map(|(id, _)| id);
        if self.newest != Some(newest) {
            if let (Some(Some(before)), Some((newest, true)), Some(Some(after))) =
                (self.newest, reading.newest, self.after)
                && newest > before
                && newest > after
            {
                self.after = Some(None);
            }
            self.newest = Some(newest);
        }
        self.after.flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn id(n: u128) -> MessageId {
        MessageId(Uuid::from_u128(n))
    }

    fn window(ids: &[u128], has_older: bool) -> MessageWindow {
        MessageWindow {
            ids: ids.iter().map(|n| id(*n)).collect(),
            has_older,
            at_latest: true,
        }
    }

    #[test]
    fn goes_under_the_last_message_at_or_before_the_read_position() {
        assert_eq!(
            line_at(&window(&[1, 3, 5], false), Some(id(3))),
            Some(LineAt::Under(1))
        );
        assert_eq!(
            line_at(&window(&[1, 3, 5], false), Some(id(4))),
            Some(LineAt::Under(1))
        );
    }

    #[test]
    fn is_at_the_top_of_a_channel_whose_every_message_is_new() {
        assert_eq!(
            line_at(&window(&[2, 3], false), Some(id(1))),
            Some(LineAt::Top)
        );
    }

    #[test]
    fn is_nowhere_when_nothing_was_unread() {
        assert_eq!(line_at(&window(&[1, 2], false), None), None);
    }

    #[test]
    fn is_nowhere_when_nothing_after_the_read_position_is_loaded() {
        assert_eq!(line_at(&window(&[1, 2], false), Some(id(2))), None);
        assert_eq!(line_at(&window(&[1, 2], false), Some(id(3))), None);
    }

    #[test]
    fn is_nowhere_in_an_empty_window() {
        assert_eq!(line_at(&window(&[], false), Some(id(1))), None);
    }

    #[test]
    fn is_nowhere_when_it_belongs_above_what_is_loaded() {
        assert_eq!(line_at(&window(&[2, 3], true), Some(id(1))), None);
    }

    fn reading(last_read: u128, last_message: u128, newest: u128, mine: bool) -> Reading {
        Reading {
            read: Some((id(last_read), Some(id(last_message)))),
            held: false,
            newest: Some((id(newest), mine)),
        }
    }

    #[test]
    fn stays_where_the_channel_was_read_to_when_opened() {
        let mut line = NewMessagesLine::default();
        let unknown = Reading {
            read: None,
            held: false,
            newest: None,
        };
        assert_eq!(line.follow(unknown), None);
        assert_eq!(line.follow(reading(3, 5, 5, false)), Some(id(3)));
        // Reading moves the position at once; the line stays, and a message from someone else
        // arriving leaves it too.
        assert_eq!(line.follow(reading(5, 5, 5, false)), Some(id(3)));
        assert_eq!(line.follow(reading(5, 6, 6, false)), Some(id(3)));
    }

    #[test]
    fn is_nowhere_when_nothing_was_unread_on_opening() {
        let mut line = NewMessagesLine::default();
        assert_eq!(line.follow(reading(5, 5, 5, false)), None);
        assert_eq!(line.follow(reading(5, 6, 6, false)), None);
    }

    #[test]
    fn the_readers_own_post_ends_it() {
        let mut line = NewMessagesLine::default();
        assert_eq!(line.follow(reading(3, 5, 5, false)), Some(id(3)));
        assert_eq!(line.follow(reading(6, 6, 6, true)), None);
    }

    #[test]
    fn the_readers_own_newest_message_on_opening_leaves_it() {
        let mut line = NewMessagesLine::default();
        assert_eq!(line.follow(reading(3, 5, 5, true)), Some(id(3)));
        // Loading older messages changes nothing at the bottom.
        assert_eq!(line.follow(reading(3, 5, 5, true)), Some(id(3)));
    }

    #[test]
    fn marking_unread_while_open_moves_it() {
        let mut line = NewMessagesLine::default();
        assert_eq!(line.follow(reading(5, 5, 5, false)), None);
        let marked = Reading {
            held: true,
            ..reading(2, 5, 5, false)
        };
        assert_eq!(line.follow(marked), Some(id(2)));
    }
}
