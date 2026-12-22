//! What assistive technology is told of a conversation's messages, on screen and out of view,
//! kept between frames: every frame names every row while it listens, and reading one message
//! (`crate::heard`) parses its Markdown and looks through the records it names.

use crate::heard::Heard;
use aspen_client_core::i18n;
use aspen_client_core::store::Topic;
use aspen_wire::{ChannelId, MessageId};
use gpui_kit::SharedString;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;
use web_time::Instant;

/// How long one frame reads texts not read yet, so a page of long messages landing holds up no
/// input; the rest are read by the frames after.
const ALLOWANCE: Duration = Duration::from_millis(4);

/// How many rows out of view one frame tells of for the first time. A browser makes elements of
/// each and lays them out within the frame (`accesskit_dom`): a full window's at once held a fast
/// desktop for 50 milliseconds, and these hold it for about 5.
pub const NEW_ROWS: usize = 24;

/// One message as it is told.
#[derive(Clone)]
pub struct Told {
    pub heard: Rc<Heard>,
    /// The whole of it as one string, which its row is named.
    pub name: SharedString,
    /// Whether the message was read, or only who wrote it and when.
    read: bool,
    /// Whether a record it was read from may have changed since; told as it was until read again.
    stale: bool,
}

impl Told {
    fn new(heard: Heard, read: bool) -> Told {
        Told {
            name: heard.whole().into(),
            heard: Rc::new(heard),
            read,
            stale: false,
        }
    }

    /// Whether it is told whole and as it now is.
    fn current(&self) -> bool {
        self.read && !self.stale && self.heard.until.is_none_or(|until| Instant::now() < until)
    }
}

/// A message's row, in the list or (`true`) at the head of its thread's panel.
pub type Row = (MessageId, bool);

#[derive(Default)]
pub struct Hearing {
    told: RefCell<HashMap<MessageId, Told>>,
    /// The language they were read in.
    locale: RefCell<String>,
    /// When the frame being drawn stops reading, set by the first message it reads.
    until: Cell<Option<Instant>>,
    /// The rows told of since assistive technology began to listen, which every later frame tells
    /// of.
    begun: RefCell<HashSet<MessageId>>,
    /// The row focus is in, as it was named when focus arrived ([`Hearing::name`]).
    steady: RefCell<Option<(Row, Told)>>,
}

impl Hearing {
    /// Begins a frame, with an allowance of its own.
    pub fn begin(&self) {
        self.until.set(None);
        let shown = i18n::shown().locale;
        if *self.locale.borrow() != shown {
            self.told.borrow_mut().clear();
            self.locale.replace(shown);
        }
    }

    /// Begins telling of rows: of those `drawn`, which are told of as drawn and must go on being
    /// once out of view, and of the first [`NEW_ROWS`] not yet told of in `outward`, every other
    /// row from the nearest to the farthest. Whether that leaves none for the frames after.
    pub fn tell_more(
        &self,
        drawn: impl Iterator<Item = MessageId>,
        outward: impl Iterator<Item = MessageId>,
    ) -> bool {
        let mut begun = self.begun.borrow_mut();
        begun.extend(drawn);
        let mut waiting = outward.filter(|id| !begun.contains(id));
        let next: Vec<_> = waiting.by_ref().take(NEW_ROWS).collect();
        let all = waiting.next().is_none();
        begun.extend(next);
        all
    }

    /// Whether the row of `id` is told of yet.
    pub fn tells(&self, id: MessageId) -> bool {
        self.begun.borrow().contains(&id)
    }

    /// Nothing listens: whatever listens next is told of every row anew.
    pub fn stop_telling(&self) {
        self.begun.borrow_mut().clear();
    }

    /// Message `id`, on screen, as `read` reads it: whole, whatever the frame has read already, as
    /// focus may be on it.
    pub fn on_screen(&self, id: MessageId, read: impl FnOnce() -> Heard) -> Told {
        let mut told = self.told.borrow_mut();
        match told.get(&id) {
            Some(held) if held.current() => held.clone(),
            _ => {
                let read = Told::new(read(), true);
                told.insert(id, read.clone());
                read
            }
        }
    }

    /// What `row` is named: `told`, but for the row focus is in, which keeps the name it
    /// had when focus arrived for as long as its message says the same. A screen reader says a
    /// focused row's name again, from its start, each time it changes: every reaction, vote, and
    /// reply to a message being listened to would begin it over.
    pub fn name(&self, row: Row, told: &Told, focused: bool) -> SharedString {
        let mut steady = self.steady.borrow_mut();
        let held = steady.as_ref().filter(|(held, _)| *held == row);
        if !focused {
            if held.is_some() {
                *steady = None;
            }
            return told.name.clone();
        }
        match held {
            Some((_, kept)) if kept.heard.says_the_same(&told.heard) => kept.name.clone(),
            _ => {
                *steady = Some((row, told.clone()));
                told.name.clone()
            }
        }
    }

    /// Message `id`, out of view, as `read` reads it, and whether it is told whole: of one the
    /// frame had no time to read only `unread` is told, or what it was before it changed.
    pub fn out_of_view(
        &self,
        id: MessageId,
        unread: impl FnOnce() -> Heard,
        read: impl FnOnce() -> Heard,
    ) -> (Told, bool) {
        let mut told = self.told.borrow_mut();
        let held = told.get(&id);
        if let Some(held) = held.filter(|held| held.current()) {
            return (held.clone(), true);
        }
        let now = Instant::now();
        let until = self.until.get().unwrap_or(now + ALLOWANCE);
        self.until.set(Some(until));
        if now >= until {
            let late = match held {
                Some(held) => held.clone(),
                None => Told::new(unread(), false),
            };
            told.insert(id, late.clone());
            return (late, false);
        }
        let read = Told::new(read(), true);
        told.insert(id, read.clone());
        (read, true)
    }

    /// Reads again, in time, what a change of `topics` may have changed.
    pub fn changed(&mut self, topics: &[Topic]) {
        let told = self.told.get_mut();
        for topic in topics {
            match topic {
                Topic::Message(id)
                | Topic::Link(id)
                | Topic::Reactions(id)
                | Topic::Annotations(id) => told
                    .iter_mut()
                    .filter(|(told_of, held)| **told_of == *id || held.heard.from.contains(id))
                    .for_each(|(_, held)| held.stale = true),
                Topic::Channel(thread) => stale_thread(told, *thread),
                // Name a message's author, its text, or what it carries, or say whether the
                // reader saved it, its channel pinned it, or the reader blocked whom it quotes.
                Topic::User(_)
                | Topic::Me
                | Topic::Community(_)
                | Topic::Nicknames(_)
                | Topic::Roles(_)
                | Topic::Emoji(_)
                | Topic::Poll(_)
                | Topic::Attachment(_)
                | Topic::Pins(_)
                | Topic::Saved
                | Topic::Silenced
                | Topic::Plugins => {
                    told.values_mut().for_each(|held| held.stale = true);
                }
                _ => {}
            }
        }
    }

    /// Reads message `id` again, in time: the reader revealed a spoiler of it.
    pub fn revealed(&mut self, id: MessageId) {
        if let Some(held) = self.told.get_mut().get_mut(&id) {
            held.stale = true;
        }
    }

    /// Keeps what is told of the messages `held` alone.
    pub fn retain(&mut self, held: &HashSet<MessageId>) {
        self.told.get_mut().retain(|id, _| held.contains(id));
        self.begun.get_mut().retain(|id| held.contains(id));
    }
}

/// Has the message that `thread` starts from read again: its replies are counted.
fn stale_thread(told: &mut HashMap<MessageId, Told>, thread: ChannelId) {
    told.values_mut()
        .filter(|held| held.heard.thread == Some(thread))
        .for_each(|held| held.stale = true);
}

#[cfg(test)]
mod tests {
    use super::{ALLOWANCE, Hearing, NEW_ROWS, Told};
    use crate::heard::Heard;
    use aspen_client_core::store::Topic;
    use aspen_wire::{ChannelId, MessageId};
    use uuid::Uuid;

    fn said(text: &str) -> Heard {
        Heard::of("Ada", &[text], &[], "today")
    }

    fn tell(hearing: &Hearing, id: MessageId, text: &str, slow: bool) -> (Told, bool) {
        hearing.out_of_view(
            id,
            || Heard::unread("Ada".into(), "today".into()),
            || {
                if slow {
                    std::thread::sleep(ALLOWANCE);
                }
                said(text)
            },
        )
    }

    #[test]
    fn a_frame_reads_for_its_allowance_and_the_next_goes_on() {
        let mut hearing = Hearing::default();
        let [first, second] = [1, 2].map(|id| MessageId::from(Uuid::from_u128(id)));
        hearing.begin();
        assert!(tell(&hearing, first, "first", true).1);
        let (late, whole) = tell(&hearing, second, "second", false);
        assert!(!whole);
        assert_eq!(late.name.as_ref(), "Ada, today");

        hearing.begin();
        let (read, whole) = tell(&hearing, second, "second", false);
        assert!(whole);
        assert_eq!(read.name.as_ref(), "Ada, second, today");
        // Kept as read, whatever is offered, until it changes.
        let name = |hearing: &Hearing| tell(hearing, first, "changed", false).0.name;
        assert_eq!(name(&hearing).as_ref(), "Ada, first, today");
        hearing.changed(&[Topic::Message(first)]);
        hearing.begin();
        assert_eq!(name(&hearing).as_ref(), "Ada, changed, today");
    }

    #[test]
    fn a_row_on_screen_is_read_whatever_the_frame_has_read() {
        let hearing = Hearing::default();
        let [slow, shown] = [1, 2].map(|id| MessageId::from(Uuid::from_u128(id)));
        hearing.begin();
        tell(&hearing, slow, "slow", true);
        assert!(!tell(&hearing, shown, "shown", false).1);
        let told = hearing.on_screen(shown, || said("shown"));
        assert_eq!(told.name.as_ref(), "Ada, shown, today");
    }

    #[test]
    fn a_message_is_read_again_when_what_it_was_read_from_changes() {
        let mut hearing = Hearing::default();
        let [reply, original, other] = [1, 2, 3].map(|id| MessageId::from(Uuid::from_u128(id)));
        let thread = ChannelId::from(Uuid::from_u128(9));
        let read = |hearing: &Hearing| {
            let mut again = false;
            hearing.on_screen(reply, || {
                again = true;
                let mut heard = said("a reply");
                heard.from = vec![original];
                heard.thread = Some(thread);
                heard
            });
            again
        };
        assert!(read(&hearing));
        for (topic, again) in [
            (Topic::Message(original), true),
            (Topic::Message(other), false),
            (Topic::Reactions(reply), true),
            (Topic::Channel(thread), true),
            (Topic::Channel(ChannelId::from(Uuid::from_u128(8))), false),
            (Topic::Saved, true),
        ] {
            hearing.changed(std::slice::from_ref(&topic));
            assert_eq!(read(&hearing), again, "{topic:?}");
        }
    }

    #[test]
    fn a_focused_row_keeps_its_name_while_its_message_says_the_same() {
        let hearing = Hearing::default();
        let id = MessageId::from(Uuid::from_u128(1));
        let told =
            |text, since: &[&str]| Told::new(Heard::of("Ada", &[text], since, "today"), true);
        let name = |told: &Told, focused| hearing.name((id, false), told, focused).to_string();
        assert_eq!(name(&told("hello", &[]), true), "Ada, hello, today");
        let liked = told("hello", &["1 like"]);
        assert_eq!(name(&liked, true), "Ada, hello, today");
        // Its text is said again once, with what has become of it since.
        let edited = told("hello again", &["Edited"]);
        assert_eq!(name(&edited, true), "Ada, hello again, Edited, today");
        // Focus leaving, the name is what it has become.
        assert_eq!(name(&liked, false), "Ada, hello, 1 like, today");
        assert_eq!(name(&liked, true), "Ada, hello, 1 like, today");
    }

    #[test]
    fn a_frame_tells_of_the_nearest_rows_and_the_next_goes_on() {
        let mut hearing = Hearing::default();
        let ids: Vec<_> = (0..NEW_ROWS as u128 * 2 + 3)
            .map(|id| MessageId::from(Uuid::from_u128(id)))
            .collect();
        let told = |hearing: &Hearing| ids.iter().filter(|id| hearing.tells(**id)).count();
        let frame = |hearing: &Hearing| {
            hearing.tell_more(ids[..2].iter().copied(), ids[2..].iter().copied())
        };
        assert!(!frame(&hearing));
        assert_eq!(told(&hearing), 2 + NEW_ROWS);
        assert!(hearing.tells(ids[1 + NEW_ROWS]) && !hearing.tells(ids[2 + NEW_ROWS]));
        assert!(!frame(&hearing));
        assert!(frame(&hearing), "the last of them is told of");
        assert_eq!(told(&hearing), ids.len());

        hearing.retain(&ids[..5].iter().copied().collect());
        assert_eq!(told(&hearing), 5);
        hearing.stop_telling();
        assert_eq!(told(&hearing), 0);
    }
}
