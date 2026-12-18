//! What assistive technology is told of the messages out of view, kept between frames: the whole
//! window is told in every frame drawn while it listens, and reading one message's text (its
//! spoilers hidden and its tags named) parses its Markdown.

use aspen_client_core::i18n;
use aspen_client_core::store::Topic;
use aspen_wire::MessageId;
use gpui_kit::SharedString;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use web_time::Instant;

/// How long one frame reads texts not read yet, so a page of long messages landing holds up no
/// input; the rest are read by the frames after.
const ALLOWANCE: Duration = Duration::from_millis(4);

/// One message as it is told.
#[derive(Clone)]
pub struct Told {
    /// Who wrote it and when.
    pub label: SharedString,
    /// What it says, once read.
    pub text: Option<String>,
    /// Whether a record either was read from may have changed since; told as it was until read
    /// again.
    stale: bool,
}

#[derive(Default)]
pub struct Hearing {
    told: RefCell<HashMap<MessageId, Told>>,
    /// The language they were read in.
    locale: RefCell<String>,
    /// When the frame being drawn stops reading, set by the first message it reads.
    until: Cell<Option<Instant>>,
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

    /// Message `id` as `label` and `text` have it, and whether it is told whole: the text of one
    /// the frame had no time to read is missing, or as it was before it changed.
    pub fn of(
        &self,
        id: MessageId,
        label: impl FnOnce() -> SharedString,
        text: impl FnOnce() -> String,
    ) -> (Told, bool) {
        let mut told = self.told.borrow_mut();
        let held = told.get(&id);
        if let Some(held) = held
            && !held.stale
            && held.text.is_some()
        {
            return (held.clone(), true);
        }
        let now = Instant::now();
        let until = self.until.get().unwrap_or(now + ALLOWANCE);
        self.until.set(Some(until));
        if now >= until {
            let late = match held {
                Some(held) => held.clone(),
                None => Told {
                    label: label(),
                    text: None,
                    stale: false,
                },
            };
            told.insert(id, late.clone());
            return (late, false);
        }
        let read = Told {
            label: label(),
            text: Some(text()),
            stale: false,
        };
        told.insert(id, read.clone());
        (read, true)
    }

    /// Reads again, in time, what a change of `topics` may have changed.
    pub fn changed(&mut self, topics: &[Topic]) {
        let told = self.told.get_mut();
        for topic in topics {
            match topic {
                Topic::Message(id) => {
                    if let Some(held) = told.get_mut(id) {
                        held.stale = true;
                    }
                }
                // Names a message's author, its text, or what it records are written with.
                Topic::User(_)
                | Topic::Me
                | Topic::Community(_)
                | Topic::Nicknames(_)
                | Topic::Roles(_)
                | Topic::Emoji(_)
                | Topic::Poll(_)
                | Topic::Attachment(_) => {
                    told.values_mut().for_each(|held| held.stale = true);
                }
                _ => {}
            }
        }
    }

    /// Keeps what is told of the messages `held` alone.
    pub fn retain(&mut self, held: &HashSet<MessageId>) {
        self.told.get_mut().retain(|id, _| held.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::{ALLOWANCE, Hearing, Told};
    use aspen_client_core::store::Topic;
    use aspen_wire::MessageId;
    use uuid::Uuid;

    fn tell(hearing: &Hearing, id: MessageId, text: &str, slow: bool) -> (Told, bool) {
        hearing.of(
            id,
            || "Ada, today".into(),
            || {
                if slow {
                    std::thread::sleep(ALLOWANCE);
                }
                text.to_owned()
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
        assert_eq!((late.label.as_ref(), late.text), ("Ada, today", None));

        hearing.begin();
        let (read, whole) = tell(&hearing, second, "second", false);
        assert!(whole);
        assert_eq!(read.text.as_deref(), Some("second"));
        // Kept as read, whatever is offered, until it changes.
        assert_eq!(
            tell(&hearing, first, "changed", false).0.text.as_deref(),
            Some("first")
        );
        hearing.changed(&[Topic::Message(first)]);
        assert_eq!(
            tell(&hearing, first, "changed", false).0.text.as_deref(),
            Some("changed")
        );
    }
}
