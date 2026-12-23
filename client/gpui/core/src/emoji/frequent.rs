//! The emoji the reader picks most, kept on the device as the TypeScript client's picker keeps
//! them (`emoji-picker-react`'s `setSuggested` and `getSuggested`): under its key, in its shape,
//! as many as it keeps, and in its order, so the picker's Frequently Used section holds what the
//! TypeScript client's would after the same picks.

use super::data;
use crate::net::Storage;
use aspen_wire::CustomEmojiId;
use serde::{Deserialize, Serialize};

/// Where the picks are kept (`SUGGESTED_LS_KEY`).
pub const KEY: &str = "epr_suggested";

/// How many different emoji are kept, the most recently picked first; a pick of a new one past
/// this many forgets the one picked longest ago.
pub const KEPT: usize = 14;

/// One emoji picked, as the picker writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Picked {
    /// The emoji as picked (a unicode emoji in the tone it was picked in), as [`unified`] writes
    /// it, or a custom emoji's id in lower case.
    unified: String,
    /// The emoji in no tone; kept for the TypeScript client, which writes it and reads nothing
    /// from it.
    original: String,
    count: u64,
}

/// An emoji the reader picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frequent {
    /// The emoji at `at` in [`data::all`], as `glyph`, the tone it was picked in.
    Unicode {
        at: usize,
        glyph: &'static str,
    },
    Custom(CustomEmojiId),
}

/// A unicode emoji as the picker's data names it (its `u`): each code point in lower-case hex of
/// at least four digits, joined by hyphens (`00a9-fe0f`).
pub fn unified(glyph: &str) -> String {
    glyph
        .chars()
        .map(|c| format!("{:04x}", u32::from(c)))
        .collect::<Vec<_>>()
        .join("-")
}

/// The picks kept, in the order they were last picked, or none where what is kept does not read
/// as the picker writes it.
fn kept(storage: &dyn Storage) -> Vec<Picked> {
    storage
        .get(KEY)
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// The emoji the reader picked, the most picked first and, among those picked as often, the most
/// recently picked (`SuggestionMode.FREQUENT`'s sort, which is stable); a custom emoji may be one
/// the picker no longer offers, and a unicode emoji this build's data lacks is left out.
pub fn read(storage: &dyn Storage) -> Vec<Frequent> {
    let mut picked = kept(storage);
    picked.sort_by_key(|picked| std::cmp::Reverse(picked.count));
    picked
        .iter()
        .filter_map(|picked| of(&picked.unified))
        .collect()
}

/// What a kept `unified` names.
fn of(unified: &str) -> Option<Frequent> {
    // A custom emoji's id, hyphenated, as `customToRegularEmoji` writes it.
    if let Some(id) = super::custom_id_of(&format!("<:{unified}>")) {
        return Some(Frequent::Custom(id));
    }
    let glyph: String = unified
        .split('-')
        .map(|hex| u32::from_str_radix(hex, 16).ok().and_then(char::from_u32))
        .collect::<Option<_>>()?;
    let at = data::find(&glyph)?;
    let record = &data::all()[at];
    let glyph = std::iter::once(record.glyph)
        .chain(record.tones.into_iter().flatten())
        .find(|known| *known == glyph)?;
    Some(Frequent::Unicode { at, glyph })
}

/// Counts a pick of `picked`, moving it to the front of what is kept.
pub fn record(storage: &dyn Storage, picked: Frequent) {
    let (unified, original) = match picked {
        Frequent::Unicode { at, glyph } => (unified(glyph), unified(data::all()[at].glyph)),
        Frequent::Custom(id) => {
            let id = id.0.hyphenated().to_string();
            (id.clone(), id)
        }
    };
    let mut kept = kept(storage);
    let mut entry = match kept.iter().position(|held| held.unified == unified) {
        Some(at) => kept.remove(at),
        None => Picked {
            unified,
            original,
            count: 0,
        },
    };
    entry.count += 1;
    kept.insert(0, entry);
    kept.truncate(KEPT);
    let text = serde_json::to_string(&kept).expect("picks are plain JSON");
    storage.set(KEY, &text);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::MemoryStorage;
    use uuid::Uuid;

    fn unicode(glyph: &str) -> Frequent {
        of(&unified(glyph)).expect("an emoji the picker offers")
    }

    /// Every emoji the picker offers, in each tone it offers, is written as one of the picker's
    /// data's names, and every name of an emoji or tone it offers reads back as it. (The data's
    /// variations of two tones at once are names the picker draws no emoji as.)
    #[test]
    fn every_emoji_is_written_as_the_pickers_data_writes_it() {
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/app/node_modules/emoji-picker-react/dist/data/emojis-en.json");
        let data: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&data).unwrap()).unwrap();
        let mut names = std::collections::HashSet::new();
        for (category, emoji) in data["emojis"].as_object().unwrap() {
            if category == "custom" {
                continue;
            }
            for emoji in emoji.as_array().unwrap() {
                let variations = emoji["v"].as_array().into_iter().flatten();
                for name in std::iter::once(&emoji["u"]).chain(variations) {
                    names.insert(name.as_str().unwrap().to_owned());
                }
            }
        }
        for record in data::all() {
            for glyph in std::iter::once(record.glyph).chain(record.tones.into_iter().flatten()) {
                let name = unified(glyph);
                assert!(
                    names.contains(&name),
                    "{glyph} is written {name}, which the data lacks"
                );
                assert!(matches!(
                    of(&name),
                    Some(Frequent::Unicode { glyph: read, .. }) if read == glyph
                ));
            }
        }
    }

    #[test]
    fn picks_are_kept_as_the_typescript_client_keeps_them() {
        let storage = MemoryStorage::default();
        record(&storage, unicode("©️"));
        record(&storage, unicode("👍🏽"));
        record(&storage, unicode("©️"));
        assert_eq!(
            storage.get(KEY).unwrap(),
            r#"[{"unified":"00a9-fe0f","original":"00a9-fe0f","count":2},{"unified":"1f44d-1f3fd","original":"1f44d","count":1}]"#
        );
    }

    #[test]
    fn the_most_picked_come_first_then_the_most_recent() {
        let storage = MemoryStorage::default();
        for glyph in ["😀", "🚀", "🚀", "🎉", "🍕"] {
            record(&storage, unicode(glyph));
        }
        assert_eq!(
            read(&storage),
            ["🚀", "🍕", "🎉", "😀"].map(unicode).to_vec()
        );
    }

    #[test]
    fn a_tone_is_its_own_emoji() {
        let storage = MemoryStorage::default();
        record(&storage, unicode("👍"));
        record(&storage, unicode("👍🏿"));
        assert_eq!(read(&storage), [unicode("👍🏿"), unicode("👍")]);
        assert!(matches!(
            unicode("👍🏿"),
            Frequent::Unicode {
                glyph: "👍🏿", ..
            }
        ));
    }

    /// As `setSuggested` keeps them: the fourteen picked most recently, however often the one
    /// forgotten was picked.
    #[test]
    fn the_fifteenth_forgets_the_one_picked_longest_ago() {
        let storage = MemoryStorage::default();
        let all: Vec<Frequent> = (0..=KEPT)
            .map(|at| Frequent::Unicode {
                at,
                glyph: data::all()[at].glyph,
            })
            .collect();
        record(&storage, all[0]);
        record(&storage, all[0]);
        for picked in &all[1..KEPT] {
            record(&storage, *picked);
        }
        assert_eq!(
            read(&storage)[0],
            all[0],
            "the one picked twice comes first"
        );
        record(&storage, all[KEPT]);
        let read = read(&storage);
        assert_eq!(read.len(), KEPT);
        assert!(
            !read.contains(&all[0]),
            "the one picked longest ago is forgotten"
        );
        assert_eq!(read[0], all[KEPT]);
    }

    #[test]
    fn a_custom_emoji_is_kept_by_its_id_in_lower_case() {
        let storage = MemoryStorage::default();
        let id =
            CustomEmojiId::from(Uuid::parse_str("0193A5B2-7C4D-7E8F-9A0B-1C2D3E4F5A6B").unwrap());
        record(&storage, Frequent::Custom(id));
        assert!(
            storage
                .get(KEY)
                .unwrap()
                .contains(r#""unified":"0193a5b2-7c4d-7e8f-9a0b-1c2d3e4f5a6b""#)
        );
        assert_eq!(read(&storage), [Frequent::Custom(id)]);
    }

    #[test]
    fn what_does_not_read_as_picks_is_none() {
        let storage = MemoryStorage::default();
        storage.set(KEY, "not json");
        assert!(read(&storage).is_empty());
        record(&storage, unicode("😀"));
        assert_eq!(read(&storage), [unicode("😀")]);
        storage.set(KEY, r#"[{"unified":"zz","original":"zz","count":9}]"#);
        assert!(
            read(&storage).is_empty(),
            "an emoji this build lacks is left out"
        );
    }
}
