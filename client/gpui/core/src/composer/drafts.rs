//! Drafts (`drafts.ts`): what someone has written in a message box and not sent, kept on this
//! device per account and per channel (a thread is a channel of its own), so it waits for them
//! wherever they went meanwhile. Files already uploaded stay with it; the server keeps an
//! uploaded file until it is sent or removed.
//!
//! A box notes its draft as it changes (`note`), in memory, and keeps it in storage a moment
//! later (`write`). A box that takes another's place renders before the one leaving has kept
//! its draft, so what is read comes from memory first. In storage all drafts are one entry,
//! `aspen.drafts`, read and written whole, in the shape and under the key the TypeScript client
//! keeps them (its picks' offsets in UTF-16 code units), so a web build at the same origin reads
//! the other's: they are few and small, and the oldest go first past `MAX_DRAFTS` or
//! `MAX_AGE_MS`. Storage that cannot hold them leaves drafts for the run only.

use super::picks::{PickKind, PickTarget, Picked, PickedText, sound_picks};
use crate::net::Storage;
use crate::sync::Reply;
use aspen_wire::message_enum::Attachment;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const STORAGE_KEY: &str = "aspen.drafts";
pub const MAX_DRAFTS: usize = 200;
pub const MAX_AGE_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// What a box holds, as it is noted and kept.
#[derive(Debug, Clone, Default)]
pub struct Draft {
    /// The text as written, not as sent, with what was picked in it and where: the names to
    /// read a sent text back by may not have loaded when a box opens, or may have changed.
    pub held: PickedText,
    /// Files uploaded for it.
    pub attachments: Vec<Attachment>,
    /// In a thread, whether to show the reply in its parent channel too.
    pub echo: bool,
    /// The message it replies to.
    pub reply: Option<Reply>,
    /// When it is to be sent, as epoch milliseconds, while the box is set to schedule it.
    pub scheduled_for: Option<i64>,
}

impl Draft {
    /// Whether it holds nothing worth keeping.
    pub fn is_empty(&self) -> bool {
        self.held.text.trim().is_empty() && self.attachments.is_empty()
    }
}

/// A pick as storage holds it: offsets in UTF-16 code units.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredPick {
    kind: PickKind,
    id: String,
    start: usize,
    end: usize,
}

/// A draft as storage holds it (`Draft` in `drafts.ts`). Whatever another version wrote that
/// does not read as this is no draft.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    text: String,
    /// Read one by one, so a pick another version shaped otherwise loses only itself.
    #[serde(default)]
    picks: Vec<serde_json::Value>,
    #[serde(default)]
    attachments: Vec<Attachment>,
    #[serde(default)]
    echo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reply: Option<Reply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scheduled_for: Option<i64>,
    saved_at: i64,
}

/// The UTF-8 offset in `text` of `units` UTF-16 code units, if that falls between characters.
fn byte_offset(text: &str, units: usize) -> Option<usize> {
    let mut counted = 0;
    for (at, c) in text.char_indices() {
        if counted == units {
            return Some(at);
        }
        if counted > units {
            return None;
        }
        counted += c.len_utf16();
    }
    (counted == units).then_some(text.len())
}

fn utf16_offset(text: &str, bytes: usize) -> usize {
    text[..bytes].encode_utf16().count()
}

impl Stored {
    fn of(draft: &Draft, saved_at: i64) -> Stored {
        let text = &draft.held.text;
        Stored {
            text: text.clone(),
            picks: draft
                .held
                .picks
                .iter()
                .map(|pick| {
                    serde_json::to_value(StoredPick {
                        kind: pick.target.kind,
                        id: pick.target.id.clone(),
                        start: utf16_offset(text, pick.start),
                        end: utf16_offset(text, pick.end),
                    })
                    .expect("a pick serializes")
                })
                .collect(),
            attachments: draft.attachments.clone(),
            echo: draft.echo,
            reply: draft.reply,
            scheduled_for: draft.scheduled_for,
            saved_at,
        }
    }

    /// The draft kept, its picks checked: storage may hold what another version of the app
    /// kept.
    fn draft(&self) -> Draft {
        let picks = self
            .picks
            .iter()
            .filter_map(|value| serde_json::from_value::<StoredPick>(value.clone()).ok())
            .filter_map(|pick| {
                Some(Picked {
                    start: byte_offset(&self.text, pick.start)?,
                    end: byte_offset(&self.text, pick.end)?,
                    target: PickTarget {
                        kind: pick.kind,
                        id: pick.id,
                    },
                })
            })
            .collect();
        Draft {
            held: PickedText {
                picks: sound_picks(&self.text, picks),
                text: self.text.clone(),
            },
            attachments: self.attachments.clone(),
            echo: self.echo,
            reply: self.reply,
            scheduled_for: self.scheduled_for,
        }
    }
}

/// Every draft an install keeps, by account and place.
#[derive(Clone)]
pub struct Drafts(Rc<Inner>);

struct Inner {
    storage: Rc<dyn Storage>,
    /// The latest draft of each box this run has had, kept or not; `None` for none.
    noted: RefCell<HashMap<String, Option<Draft>>>,
}

fn key_of(user: &str, place: &str) -> String {
    format!("{user}:{place}")
}

impl Drafts {
    pub fn new(storage: Rc<dyn Storage>) -> Drafts {
        Drafts(Rc::new(Inner {
            storage,
            noted: RefCell::default(),
        }))
    }

    /// Every kept draft, by key; nothing when storage holds none, or something that is no list
    /// of drafts. A single entry that does not read as a draft is left out alone.
    fn read_all(&self) -> Vec<(String, Stored)> {
        let Some(stored) = self.0.storage.get(STORAGE_KEY) else {
            return Vec::new();
        };
        match serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&stored) {
            Ok(all) => all
                .into_iter()
                .filter_map(|(key, value)| Some((key, serde_json::from_value(value).ok()?)))
                .collect(),
            Err(error) => {
                log::warn!("kept drafts do not read as drafts: {error}");
                Vec::new()
            }
        }
    }

    /// The draft of `place` (a channel's id) for `user`, if one was noted or kept.
    pub fn read(&self, user: &str, place: &str) -> Option<Draft> {
        let key = key_of(user, place);
        if let Some(latest) = self.0.noted.borrow().get(&key) {
            return latest.clone();
        }
        self.read_all()
            .into_iter()
            .find(|(kept, _)| *kept == key)
            .map(|(_, stored)| stored.draft())
    }

    /// Notes the draft of `place` as it stands, for `read`, before it is kept.
    pub fn note(&self, user: &str, place: &str, draft: Option<&Draft>) {
        self.0.noted.borrow_mut().insert(
            key_of(user, place),
            draft.filter(|draft| !draft.is_empty()).cloned(),
        );
    }

    /// Keeps `draft` for `place`, or forgets it when it is empty or `None`, and lets the oldest
    /// drafts go when there are too many or they are too old. `now` is the device's clock, in
    /// epoch milliseconds, which stamped every draft kept.
    pub fn write(&self, user: &str, place: &str, draft: Option<&Draft>, now: i64) {
        self.note(user, place, draft);
        let key = key_of(user, place);
        let kept = draft.filter(|draft| !draft.is_empty());
        let all = self.read_all();
        if kept.is_none() && !all.iter().any(|(other, _)| *other == key) {
            return;
        }
        let mut entries: Vec<(String, Stored)> =
            all.into_iter().filter(|(other, _)| *other != key).collect();
        if let Some(draft) = kept {
            entries.push((key, Stored::of(draft, now)));
        }
        let before: Vec<String> = entries.iter().map(|(key, _)| key.clone()).collect();
        entries.retain(|(_, stored)| now - stored.saved_at <= MAX_AGE_MS);
        // The newest first; a sort that keeps order keeps ties as storage listed them.
        entries.sort_by_key(|(_, stored)| std::cmp::Reverse(stored.saved_at));
        entries.truncate(MAX_DRAFTS);
        let mut noted = self.0.noted.borrow_mut();
        for key in before {
            if !entries.iter().any(|(kept, _)| *kept == key) {
                noted.remove(&key);
            }
        }
        drop(noted);
        let all: serde_json::Map<String, serde_json::Value> = entries
            .into_iter()
            .map(|(key, stored)| {
                (
                    key,
                    serde_json::to_value(stored).expect("a draft serializes"),
                )
            })
            .collect();
        self.0.storage.set(
            STORAGE_KEY,
            &serde_json::to_string(&all).expect("drafts serialize"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::MemoryStorage;

    const A: &str = "01a0e95a-8b0f-75df-a00b-29a4f0b878d1";

    fn drafts() -> (Drafts, Rc<MemoryStorage>) {
        let storage = Rc::new(MemoryStorage::default());
        (Drafts::new(storage.clone()), storage)
    }

    fn text(text: &str) -> Draft {
        Draft {
            held: PickedText {
                text: text.to_owned(),
                picks: Vec::new(),
            },
            ..Draft::default()
        }
    }

    #[test]
    fn keeps_picks_in_utf16_as_the_typescript_client_does() {
        let (drafts, storage) = drafts();
        let held = PickedText {
            text: "😀 @kate".into(),
            picks: vec![Picked {
                target: PickTarget {
                    kind: PickKind::User,
                    id: A.into(),
                },
                start: 5,
                end: 10,
            }],
        };
        let draft = Draft {
            held: held.clone(),
            reply: Some(Reply {
                to: aspen_wire::MessageId::from(uuid::Uuid::parse_str(A).unwrap()),
                tag: false,
            }),
            ..Draft::default()
        };
        drafts.write("me", "c", Some(&draft), 1);
        let kept: serde_json::Value =
            serde_json::from_str(&storage.get(STORAGE_KEY).unwrap()).unwrap();
        assert_eq!(
            kept["me:c"]["picks"],
            serde_json::json!([{ "kind": "user", "id": A, "start": 3, "end": 8 }])
        );
        assert_eq!(
            kept["me:c"]["reply"],
            serde_json::json!({ "to": A, "tag": false })
        );
        assert_eq!(kept["me:c"]["savedAt"], 1);
        // Read again by another run, from storage alone.
        let read = Drafts::new(storage).read("me", "c").unwrap();
        assert_eq!((read.held, read.reply), (draft.held, draft.reply));
    }

    #[test]
    fn reads_what_was_noted_before_what_was_kept() {
        let (drafts, _) = drafts();
        drafts.write("me", "c", Some(&text("kept")), 1);
        drafts.note("me", "c", Some(&text("newer")));
        assert_eq!(drafts.read("me", "c").unwrap().held.text, "newer");
        drafts.note("me", "c", Some(&text("  ")));
        assert!(drafts.read("me", "c").is_none());
        assert!(drafts.read("other", "c").is_none());
    }

    #[test]
    fn forgets_empty_drafts_and_lets_the_oldest_go() {
        let (drafts, storage) = drafts();
        drafts.write("me", "gone", Some(&text("x")), 0);
        drafts.write("me", "gone", Some(&text(" \n")), 1);
        assert_eq!(storage.get(STORAGE_KEY).as_deref(), Some("{}"));
        for at in 0..=MAX_DRAFTS {
            drafts.write("me", &at.to_string(), Some(&text("x")), at as i64);
        }
        let kept: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&storage.get(STORAGE_KEY).unwrap()).unwrap();
        assert_eq!(kept.len(), MAX_DRAFTS);
        assert!(!kept.contains_key("me:0"));
        assert!(drafts.read("me", "0").is_none());
        // Past the age limit, a draft goes with the next write.
        drafts.write("me", "late", Some(&text("x")), MAX_AGE_MS + 2);
        assert!(drafts.read("me", "1").is_none());
        assert!(drafts.read("me", "late").is_some());
    }

    #[test]
    fn leaves_out_what_another_version_kept_in_another_shape() {
        let (drafts, storage) = drafts();
        storage.set(
            STORAGE_KEY,
            &serde_json::json!({
                "me:a": { "text": "@alice hi", "picks": [{ "text": "@alice", "token": "x" }],
                          "attachments": [], "echo": false, "savedAt": 1 },
                "me:b": { "text": "hi", "savedAt": 1 },
                "me:c": { "text": "é", "picks": [{ "kind": "user", "id": A, "start": 0, "end": 1 },
                                                 { "kind": "planet", "id": A, "start": 0, "end": 1 }],
                          "savedAt": 1 },
                "me:d": 7,
            })
            .to_string(),
        );
        assert!(drafts.read("me", "a").unwrap().held.picks.is_empty());
        assert_eq!(drafts.read("me", "b").unwrap().held.text, "hi");
        assert_eq!(drafts.read("me", "c").unwrap().held.picks.len(), 1);
        assert!(drafts.read("me", "d").is_none());
        storage.set(STORAGE_KEY, "not json");
        assert!(drafts.read("me", "a").is_none());
    }
}
