//! A line of a message for showing outside it, above a reply (`replyPreview.ts`), the
//! references in sent text read as names (`decodeTags` in `tags.ts`, `decodeCustomEmoji` in
//! `customEmoji.ts`), and custom emoji typed by hand as their references (`encodeCustomEmoji`).

use crate::js;
use crate::mask_spoilers;
use crate::mentions::UUID;
use regex::{Captures, Regex};
use std::sync::LazyLock;

/// The most characters of a message a reply's line keeps; the line cuts it shorter to fit.
pub const REPLY_PREVIEW_MAX_CHARS: usize = 200;

/// A tag as the server stores it, `&` before a role's id (`TAG_REFERENCE`).
static TAG_REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("<@(&?)([0-9a-fA-F-]{36})>").expect("a valid pattern"));
static EMOJI_REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("<:({UUID})>")).expect("a valid pattern"));

/// What a reply's line shows of the message it answers: one line, each spoiler as `spoiler` so
/// the line never shows what it hides (masked before the line is cut, so no cut falls inside
/// one), the tags and custom emoji of what is left written out by `named`, and code fences left
/// out. Names are written after spoilers are found, since a name may hold what would read as a
/// marker.
pub fn reply_preview(content: &str, spoiler: &str, named: impl FnOnce(&str) -> String) -> String {
    let named = named(&mask_spoilers(content, spoiler));
    let mut line = String::with_capacity(named.len());
    let mut space = false;
    for c in without_fences(&named).chars() {
        if js::is_whitespace(c) {
            space = true;
        } else {
            if space && !line.is_empty() {
                line.push(' ');
            }
            space = false;
            line.push(c);
        }
    }
    match line.char_indices().nth(REPLY_PREVIEW_MAX_CHARS) {
        Some((cut, _)) => line[..cut].to_owned(),
        None => line,
    }
}

/// `text` with each line that opens or closes a fenced code block emptied, its line break
/// kept: a line of spaces and tabs, then three backticks or tildes (`/^[ \t]*(?:```|~~~).*$/gm`,
/// whose lines end at JavaScript's line terminators).
fn without_fences(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest
            .find(['\n', '\r', '\u{2028}', '\u{2029}'])
            .unwrap_or(rest.len());
        let (line, after) = rest.split_at(end);
        let opening = line.trim_start_matches([' ', '\t']);
        if !(opening.starts_with("```") || opening.starts_with("~~~")) {
            kept.push_str(line);
        }
        let terminator = after.chars().next().map_or(0, char::len_utf8);
        kept.push_str(&after[..terminator]);
        rest = &after[terminator..];
    }
    kept
}

/// Sent text with its tags read as names, `@username` and `@Role name`, for showing a line of
/// it. A tag `user_name` or `role_name` does not know is left as it was sent.
pub fn decode_tags(
    content: &str,
    user_name: impl Fn(&str) -> Option<String>,
    role_name: impl Fn(&str) -> Option<String>,
) -> String {
    TAG_REFERENCE
        .replace_all(content, |captures: &Captures| {
            let id = &captures[2];
            let name = if &captures[1] == "&" {
                role_name(id)
            } else {
                user_name(id)
            };
            name.map_or_else(|| captures[0].to_owned(), |name| format!("@{name}"))
        })
        .into_owned()
}

/// Sent text with each reference to a custom emoji `emoji_name` knows as `:name:`, as the
/// message box shows it. `emoji_name` is asked with the id in lower case.
pub fn decode_custom_emoji(content: &str, emoji_name: impl Fn(&str) -> Option<String>) -> String {
    EMOJI_REFERENCE
        .replace_all(content, |captures: &Captures| {
            emoji_name(&captures[1].to_ascii_lowercase())
                .map_or_else(|| captures[0].to_owned(), |name| format!(":{name}:"))
        })
        .into_owned()
}

/// A `:name:` the message box shows a custom emoji as, its name captured: a word of 2 to 32
/// characters with no colon and none of the characters JavaScript's `\s` matches (`SHOWN`).
static SHOWN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        ":([^:\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]{2,32}):",
    )
    .expect("a valid pattern")
});

/// Where `text` writes a `:name:`, whether or not an emoji has the name.
pub fn shortcodes_in(text: &str) -> Vec<std::ops::Range<usize>> {
    SHOWN.find_iter(text).map(|found| found.range()).collect()
}

/// Text typed by hand as it is sent: each `:name:` naming one of `emoji` (name and id) as its
/// reference. A name is looked up as written first, and then ignoring case when exactly one
/// emoji has it so: which names are the same ignoring case is the server's database's to say,
/// and it may keep apart two that lower-casing folds together.
pub fn encode_custom_emoji(text: &str, emoji: &[(String, String)]) -> String {
    if emoji.is_empty() {
        return text.to_owned();
    }
    let folded = |name: &str| {
        let mut found = emoji
            .iter()
            .filter(|(other, _)| other.to_lowercase() == name.to_lowercase());
        match (found.next(), found.next()) {
            (Some((_, id)), None) => Some(id),
            (Some(_), Some(_)) | (None, _) => None,
        }
    };
    SHOWN
        .replace_all(text, |captures: &Captures| {
            let name = &captures[1];
            emoji
                .iter()
                .find(|(other, _)| other == name)
                .map(|(_, id)| id)
                .or_else(|| folded(name))
                .map_or_else(
                    || captures[0].to_owned(),
                    |id| format!("<:{}>", id.to_lowercase()),
                )
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_names_after_spoilers_are_found_and_none_inside_one() {
        let named = |text: &str| text.replace("<@1>", "@a||b");
        assert_eq!(
            reply_preview("<@1> said ||<@1> did it|| to <@1>", "[spoiler]", named),
            "@a||b said [spoiler] to @a||b"
        );
    }

    const USER: &str = "11111111-1111-7111-8111-000000000001";
    const ROLE: &str = "22222222-2222-7222-8222-000000000002";
    const EMOJI: &str = "33333333-3333-7333-8333-00000000000a";

    #[test]
    fn tags_read_as_names_and_unknown_ones_stay_as_sent() {
        let users = |id: &str| (id == USER).then(|| "ada".to_owned());
        let roles = |id: &str| (id == ROLE).then(|| "Mods".to_owned());
        let unknown = "44444444-4444-7444-8444-000000000004";
        assert_eq!(
            decode_tags(
                &format!("hi <@{USER}> and <@&{ROLE}>, not <@{unknown}>"),
                users,
                roles
            ),
            format!("hi @ada and @Mods, not <@{unknown}>")
        );
    }

    #[test]
    fn custom_emoji_read_as_names_whatever_the_case_of_their_ids() {
        let named = |id: &str| (id == EMOJI).then(|| "party".to_owned());
        let upper = EMOJI.to_ascii_uppercase();
        assert_eq!(
            decode_custom_emoji(&format!("<:{upper}> <:{EMOJI}x"), named),
            format!(":party: <:{EMOJI}x")
        );
    }

    #[test]
    fn custom_emoji_typed_by_hand_are_sent_as_their_references() {
        let emoji = vec![
            ("party".to_owned(), EMOJI.to_owned()),
            (
                "Cat".to_owned(),
                "44444444-4444-7444-8444-00000000000B".to_owned(),
            ),
            (
                "cat".to_owned(),
                "55555555-5555-7555-8555-00000000000c".to_owned(),
            ),
            (
                "Dog".to_owned(),
                "66666666-6666-7666-8666-00000000000d".to_owned(),
            ),
        ];
        assert_eq!(
            encode_custom_emoji(":party: :PARTY: :Cat: :CAT: :dog: :x: : party:", &emoji),
            format!(
                "<:{EMOJI}> <:{EMOJI}> <:44444444-4444-7444-8444-00000000000b> :CAT: \
                 <:66666666-6666-7666-8666-00000000000d> :x: : party:"
            )
        );
    }
}
