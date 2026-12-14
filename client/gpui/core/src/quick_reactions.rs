//! The emoji offered to react with in one press (`quickReactions.ts`): the reader's most used,
//! topped up with the defaults.

use crate::emoji::custom_id_of;
use aspen_wire::CustomEmojiId;
use std::collections::HashSet;

/// How many emoji the quick reactions offer.
pub const QUICK_REACTIONS: usize = 5;

/// What the quick reactions offer where the reader's own most used do not fill them, in the
/// canonical form the server stores reactions in, so one already among theirs is not offered
/// twice.
pub const DEFAULT_QUICK_REACTIONS: [&str; QUICK_REACTIONS] = [
    "\u{1F604}",
    "\u{2764}\u{FE0F}",
    "\u{1F44D}",
    "\u{1F44E}",
    "\u{1F62E}",
];

/// The emoji the quick reactions offer: the reader's most used, as the server ranks them
/// (`frequent`), leaving out a custom emoji not among `usable_custom` (one whose record has not
/// come, or that has gone), then the defaults, until there are [`QUICK_REACTIONS`].
pub fn quick_reactions(frequent: &[String], usable_custom: &HashSet<CustomEmojiId>) -> Vec<String> {
    let mut chosen: Vec<String> = Vec::with_capacity(QUICK_REACTIONS);
    let candidates = frequent
        .iter()
        .map(String::as_str)
        .chain(DEFAULT_QUICK_REACTIONS);
    for emoji in candidates {
        if chosen.len() == QUICK_REACTIONS {
            break;
        }
        let usable = custom_id_of(emoji).is_none_or(|id| usable_custom.contains(&id));
        if usable && !chosen.iter().any(|held| held == emoji) {
            chosen.push(emoji.to_owned());
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0193a5b2-7c4d-7e8f-9a0b-1c2d3e4f5a6b";

    #[test]
    fn the_readers_own_come_first_and_the_defaults_fill_the_rest_once_each() {
        let frequent = vec!["\u{1F44D}".to_owned(), "\u{1F389}".to_owned()];
        assert_eq!(
            quick_reactions(&frequent, &HashSet::new()),
            vec![
                "\u{1F44D}",
                "\u{1F389}",
                "\u{1F604}",
                "\u{2764}\u{FE0F}",
                "\u{1F44E}"
            ]
        );
    }

    #[test]
    fn more_used_than_there_is_room_for_leaves_the_defaults_out() {
        let frequent: Vec<String> = ["a", "b", "c", "d", "e", "f"].map(String::from).to_vec();
        assert_eq!(
            quick_reactions(&frequent, &HashSet::new()),
            vec!["a", "b", "c", "d", "e"]
        );
    }

    #[test]
    fn a_custom_emoji_is_offered_only_while_it_can_be_used() {
        let custom = format!("<:{ID}>");
        let frequent = vec![custom.clone()];
        assert_eq!(
            quick_reactions(&frequent, &HashSet::new()),
            DEFAULT_QUICK_REACTIONS.map(String::from).to_vec()
        );
        let usable: HashSet<CustomEmojiId> = custom_id_of(&custom).into_iter().collect();
        assert_eq!(quick_reactions(&frequent, &usable)[0], custom);
    }
}
