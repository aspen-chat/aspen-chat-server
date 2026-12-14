//! Completing emoji in a message box (`useEmojiCompletion`): a colon followed by part of a name
//! offers the community's own emoji and every unicode emoji that answers to it, the community's
//! first. A unicode pick writes its glyph; a custom pick writes `:name:`, a pick of that emoji
//! (`picks`). What the emoji keyboard picks is written the same way ([`keyboard_pick`]).

use super::picks::{PickKind, PickTarget};
use crate::emoji::custom_id_of;
use crate::emoji::data::{self, Names};
use aspen_wire::CustomEmojiId;
use aspen_wire::message_enum::CustomEmoji;

/// The most emoji offered at once.
pub const MAX_SUGGESTIONS: usize = 8;
/// How much of a name must be typed after the colon before anything is offered, in UTF-16 code
/// units, as the TypeScript client counts it.
pub const MIN_QUERY_UNITS: usize = 2;

/// An emoji offered for what is typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmojiSuggestion {
    Custom { id: CustomEmojiId, name: String },
    Unicode { glyph: &'static str, name: String },
}

impl EmojiSuggestion {
    /// What a pick of it writes into the box.
    pub fn text(&self) -> String {
        match self {
            EmojiSuggestion::Custom { name, .. } => format!(":{name}:"),
            EmojiSuggestion::Unicode { glyph, .. } => (*glyph).to_owned(),
        }
    }

    /// What the text stands for; none for a glyph, which is sent as it is.
    pub fn target(&self) -> Option<PickTarget> {
        match self {
            EmojiSuggestion::Custom { id, .. } => Some(emoji_target(*id)),
            EmojiSuggestion::Unicode { .. } => None,
        }
    }

    /// How the list names it: `:name:`, a unicode emoji by its fullest name.
    pub fn label(&self) -> String {
        match self {
            EmojiSuggestion::Custom { name, .. } | EmojiSuggestion::Unicode { name, .. } => {
                format!(":{name}:")
            }
        }
    }
}

fn emoji_target(id: CustomEmojiId) -> PickTarget {
    PickTarget {
        kind: PickKind::Emoji,
        id: id.0.to_string(),
    }
}

/// Whether `query`, what follows a colon, is long enough to be offered anything.
pub fn asks(query: &str) -> bool {
    query.encode_utf16().count() >= MIN_QUERY_UNITS
}

/// The emoji offered for `query`: the community's whose names hold it, ignoring case, in the
/// order given, then unicode emoji by their names in the reader's language (`names`, none
/// while they are not loaded), at most [`MAX_SUGGESTIONS`] in all.
pub fn emoji_suggestions(
    query: &str,
    custom: &[&CustomEmoji],
    names: Option<&Names>,
) -> Vec<EmojiSuggestion> {
    let lowered = query.to_lowercase();
    let mut shown: Vec<EmojiSuggestion> = custom
        .iter()
        .filter(|emoji| emoji.name.to_lowercase().contains(&lowered))
        .map(|emoji| EmojiSuggestion::Custom {
            id: emoji.id,
            name: emoji.name.clone(),
        })
        .collect();
    if let Some(names) = names
        && shown.len() < MAX_SUGGESTIONS
    {
        let all = data::all();
        for at in data::search_names(&names.emoji, &lowered, MAX_SUGGESTIONS - shown.len()) {
            shown.push(EmojiSuggestion::Unicode {
                glyph: all[at].glyph,
                name: names.emoji[at].last().cloned().unwrap_or_default(),
            });
        }
    }
    shown.truncate(MAX_SUGGESTIONS);
    shown
}

/// What a pick from the emoji keyboard writes (`useEmojiCompletion`'s `insert`): a glyph as it
/// is, and a custom emoji's reference as `:name:`, a pick of that emoji, where the community's
/// list holds it; a reference it does not hold stays as written.
pub fn keyboard_pick(emoji: &str, custom: &[&CustomEmoji]) -> (String, Option<PickTarget>) {
    let named = custom_id_of(emoji).and_then(|id| custom.iter().find(|known| known.id == id));
    match named {
        Some(known) => (format!(":{}:", known.name), Some(emoji_target(known.id))),
        None => (emoji.to_owned(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emoji::data::{EmojiLanguage, names};
    use uuid::Uuid;

    fn custom(name: &str, n: u128) -> CustomEmoji {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::from_u128(n),
            "community": Uuid::from_u128(1),
            "name": name,
            "icon": Uuid::from_u128(2),
            "createdBy": Uuid::from_u128(3),
        }))
        .expect("a custom emoji record")
    }

    #[test]
    fn the_community_s_come_first_then_unicode_by_name() {
        let party = custom("PartyParrot", 10);
        let other = custom("cat", 11);
        let shown = emoji_suggestions(
            "par",
            &[&party, &other],
            Some(names(EmojiLanguage::english())),
        );
        assert_eq!(
            shown[0],
            EmojiSuggestion::Custom {
                id: party.id,
                name: "PartyParrot".to_owned()
            }
        );
        assert!(
            shown[1..]
                .iter()
                .all(|s| matches!(s, EmojiSuggestion::Unicode { .. }))
        );
        assert!(shown.len() <= MAX_SUGGESTIONS);
        assert!(shown.iter().any(|s| s.text() == "🥳"), "{shown:?}");
    }

    #[test]
    fn unicode_waits_for_its_names() {
        let party = custom("party", 10);
        assert_eq!(emoji_suggestions("par", &[&party], None).len(), 1);
    }

    #[test]
    fn a_custom_pick_writes_its_name_and_stands_for_its_emoji() {
        let party = custom("party", 10);
        let suggestion = EmojiSuggestion::Custom {
            id: party.id,
            name: "party".to_owned(),
        };
        assert_eq!(suggestion.text(), ":party:");
        assert_eq!(suggestion.target(), Some(emoji_target(party.id)));
        let glyph = EmojiSuggestion::Unicode {
            glyph: "😀",
            name: "grinning face".to_owned(),
        };
        assert_eq!((glyph.text(), glyph.target()), ("😀".to_owned(), None));
        assert_eq!(glyph.label(), ":grinning face:");
    }

    #[test]
    fn a_query_must_be_two_units_long() {
        assert!(!asks(""));
        assert!(!asks("a"));
        assert!(asks("ab"));
        // One astral character is two UTF-16 code units.
        assert!(asks("😀"));
    }

    #[test]
    fn the_keyboard_writes_a_known_reference_as_its_name() {
        let party = custom("party", 10);
        let reference = format!("<:{}>", party.id.0);
        assert_eq!(
            keyboard_pick(&reference, &[&party]),
            (":party:".to_owned(), Some(emoji_target(party.id)))
        );
        assert_eq!(keyboard_pick("👍", &[&party]), ("👍".to_owned(), None));
        let unknown = format!("<:{}>", Uuid::from_u128(99));
        assert_eq!(keyboard_pick(&unknown, &[&party]), (unknown.clone(), None));
    }
}
