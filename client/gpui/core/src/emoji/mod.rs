//! Emoji as reactions and references name them (`customEmoji.ts`): a unicode emoji is its own
//! text, and a community's own emoji is `<:id>` with its id in lower case. Every unicode emoji,
//! with its names in each language, is in [`data`], and the ones the reader picks most in
//! [`frequent`].

pub mod data;
pub mod frequent;

use aspen_wire::CustomEmojiId;
use uuid::Uuid;

/// The custom emoji a reaction key or reference names, or `None` for a unicode emoji
/// (`emojiIdOf`). The whole key is the reference, its id hyphenated as a UUID is written.
pub fn custom_id_of(key: &str) -> Option<CustomEmojiId> {
    let id = key.strip_prefix("<:")?.strip_suffix('>')?;
    if id.len() != HYPHENATED_LEN {
        return None;
    }
    Uuid::try_parse(id).ok().map(CustomEmojiId::from)
}

/// The length of a UUID written hyphenated, the one form a reference takes.
const HYPHENATED_LEN: usize = 36;

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0193a5b2-7c4d-7e8f-9a0b-1c2d3e4f5a6b";

    #[test]
    fn a_reference_names_its_emoji_whatever_the_case() {
        let id = Some(CustomEmojiId(Uuid::parse_str(ID).unwrap()));
        assert_eq!(custom_id_of(&format!("<:{ID}>")), id);
        assert_eq!(custom_id_of(&format!("<:{}>", ID.to_uppercase())), id);
    }

    #[test]
    fn anything_else_is_a_unicode_emoji() {
        for key in [
            "👍",
            "",
            "<:>",
            &format!("<:{ID}"),
            &format!("<:{ID}> "),
            &format!(" <:{ID}>"),
            &format!("<:{}>", ID.replace('-', "")),
            &format!("<:{{{ID}}}>"),
            &format!("<:urn:uuid:{ID}>"),
        ] {
            assert_eq!(custom_id_of(key), None, "{key:?}");
        }
    }
}
