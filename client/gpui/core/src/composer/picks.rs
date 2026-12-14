//! Picks in the text a person writes (`picks.ts`). A message box shows what was chosen from a
//! list (a person or role tagged, a custom emoji) as its plain name, and remembers each pick by
//! where it stands in the text, never by what it reads as: names repeat (two roles, a local and
//! a foreign account, the same word typed by hand in an address or a code span), so only the
//! place says which text was picked and what it stands for. The ranges are carried along as the
//! text changes, and sending replaces exactly them with what the server reads.
//!
//! Offsets here are UTF-8 bytes, as the box's own are; a draft keeps them in UTF-16 code units,
//! as the TypeScript client's do (`drafts`).

use serde::{Deserialize, Serialize};

/// What a pick stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PickKind {
    User,
    Role,
    Emoji,
    Channel,
    Community,
    /// A deployment, whose `id` is its domain.
    Deployment,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PickTarget {
    pub kind: PickKind,
    pub id: String,
}

/// A stretch of text that moves with the edits around it and ends when one reaches into it.
pub trait Span: Clone {
    fn start(&self) -> usize;
    fn end(&self) -> usize;
    /// The same span moved `delta` bytes along.
    fn moved(&self, delta: isize) -> Self;
}

/// A pick: the text from `start` to `end` stands for `target`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Picked {
    pub target: PickTarget,
    pub start: usize,
    pub end: usize,
}

impl Span for Picked {
    fn start(&self) -> usize {
        self.start
    }

    fn end(&self) -> usize {
        self.end
    }

    fn moved(&self, delta: isize) -> Self {
        Picked {
            target: self.target.clone(),
            start: self.start.saturating_add_signed(delta),
            end: self.end.saturating_add_signed(delta),
        }
    }
}

/// A stretch of text with nothing more to it (an emoticon left as typed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stretch {
    pub start: usize,
    pub end: usize,
}

impl Span for Stretch {
    fn start(&self) -> usize {
        self.start
    }

    fn end(&self) -> usize {
        self.end
    }

    fn moved(&self, delta: isize) -> Self {
        Stretch {
            start: self.start.saturating_add_signed(delta),
            end: self.end.saturating_add_signed(delta),
        }
    }
}

/// Text and the picks in it, in order of place, none overlapping another.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PickedText {
    pub text: String,
    pub picks: Vec<Picked>,
}

/// The spans left once the text from `start` to `end` has given way to text `delta` bytes
/// longer: those before it as they were, those after it moved along, and those it reached into
/// gone, their text now only text. Text put in at a span's edge is beside it, not in it.
fn carry<S: Span>(spans: &[S], start: usize, end: usize, delta: isize) -> Vec<S> {
    spans
        .iter()
        .filter_map(|span| {
            if span.end() <= start {
                Some(span.clone())
            } else if span.start() >= end {
                Some(span.moved(delta))
            } else {
                None
            }
        })
        .collect()
}

fn growth(before: usize, after: usize) -> isize {
    // A box's text is far below `isize::MAX` bytes.
    after as isize - before as isize
}

/// `held` with the text from `start` to `end` replaced by `shown` and then `after`. With
/// `target`, `shown` is a pick standing for it.
pub fn splice(
    held: &PickedText,
    start: usize,
    end: usize,
    shown: &str,
    target: Option<PickTarget>,
    after: &str,
) -> PickedText {
    let inserted = format!("{shown}{after}");
    let mut picks = carry(&held.picks, start, end, growth(end - start, inserted.len()));
    if let Some(target) = target
        && !shown.is_empty()
    {
        picks.push(Picked {
            target,
            start,
            end: start + shown.len(),
        });
        picks.sort_by_key(|pick| pick.start);
    }
    let mut text = String::with_capacity(held.text.len() + inserted.len());
    text.push_str(&held.text[..start]);
    text.push_str(&inserted);
    text.push_str(&held.text[end..]);
    PickedText { text, picks }
}

/// How many bytes `a` and `b` share from their starts, at most `limit`, ending between
/// characters of both.
fn common_prefix(a: &str, b: &str, limit: usize) -> usize {
    let mut n = 0;
    for ((at, x), y) in a.char_indices().zip(b.chars()) {
        if x != y || at + x.len_utf8() > limit {
            break;
        }
        n = at + x.len_utf8();
    }
    n
}

/// How many bytes `a` and `b` share at their ends, at most `limit`, beginning between
/// characters of both.
fn common_suffix(a: &str, b: &str, limit: usize) -> usize {
    let mut n = 0;
    for (x, y) in a.chars().rev().zip(b.chars().rev()) {
        if x != y || n + x.len_utf8() > limit {
            break;
        }
        n += x.len_utf8();
    }
    n
}

/// The text from `start` to `end` of the old text that the edit replaced, when the caret was
/// left at its end, as typing, pasting, and deleting leave it; `None` when the text after the
/// caret is not how `old` ended.
fn change_before(old: &str, next: &str, caret: usize) -> Option<(usize, usize)> {
    let tail = next.len().checked_sub(caret)?;
    if tail > old.len() || !next.is_char_boundary(caret) {
        return None;
    }
    let end = old.len() - tail;
    if !old.is_char_boundary(end) || old[end..] != next[caret..] {
        return None;
    }
    Some((common_prefix(old, next, end.min(caret)), end))
}

/// `spans` of `old` once it has become `next` by an edit in the box. `caret` is where the box's
/// caret stands after the edit, which says where the edit was when the texts alone do not (a
/// letter typed beside the same letter). Without it, or where it does not account for the
/// change, the change is taken to be the one stretch that differs, placed wherever keeps the
/// most spans: either placing leaves every kept span's own text untouched.
pub fn retype_spans<S: Span>(old: &str, spans: &[S], next: &str, caret: Option<usize>) -> Vec<S> {
    if next == old {
        return spans.to_vec();
    }
    let delta = growth(old.len(), next.len());
    if let Some((start, end)) = caret.and_then(|caret| change_before(old, next, caret)) {
        return carry(spans, start, end, delta);
    }
    let shorter = old.len().min(next.len());
    let prefix = common_prefix(old, next, shorter);
    let from_start = carry(
        spans,
        prefix,
        old.len() - common_suffix(old, next, shorter - prefix),
        delta,
    );
    let suffix = common_suffix(old, next, shorter);
    let from_end = carry(
        spans,
        common_prefix(old, next, shorter - suffix),
        old.len() - suffix,
        delta,
    );
    if from_end.len() > from_start.len() {
        from_end
    } else {
        from_start
    }
}

/// `held` once its text has become `next` by an edit in the box, its picks carried along
/// (`retype_spans`).
pub fn retype(held: &PickedText, next: &str, caret: Option<usize>) -> PickedText {
    PickedText {
        picks: retype_spans(&held.text, &held.picks, next, caret),
        text: next.to_owned(),
    }
}

/// `held` without the whitespace around its text, as it is sent.
pub fn trim_picked(held: &PickedText) -> PickedText {
    let lead = held.text.len() - held.text.trim_start().len();
    let text = held.text.trim();
    PickedText {
        picks: held
            .picks
            .iter()
            .filter(|pick| pick.start >= lead && pick.end - lead <= text.len())
            .map(|pick| pick.moved(-growth(0, lead)))
            .collect(),
        text: text.to_owned(),
    }
}

/// What a pick is sent as in a message's text, or `None` for one a message has no form for (a
/// command's channel, community, or deployment), which stays as written.
fn reference_of(target: &PickTarget) -> Option<String> {
    match target.kind {
        PickKind::User => Some(format!("<@{}>", target.id)),
        PickKind::Role => Some(format!("<@&{}>", target.id)),
        PickKind::Emoji => Some(format!("<:{}>", target.id)),
        PickKind::Channel | PickKind::Community | PickKind::Deployment => None,
    }
}

/// `held` as a message's text is sent: each pick as its reference, and the text between picks
/// as `between` makes of it (names typed by hand, which are looked up).
pub fn encode_picked(held: &PickedText, between: impl Fn(&str) -> String) -> String {
    let mut sent = String::with_capacity(held.text.len());
    let mut at = 0;
    for pick in &held.picks {
        if let Some(reference) = reference_of(&pick.target) {
            sent.push_str(&between(&held.text[at..pick.start]));
            sent.push_str(&reference);
            at = pick.end;
        }
    }
    sent.push_str(&between(&held.text[at..]));
    sent
}

/// The names a sent message's references are shown by; `None` for one not known.
pub trait PickNames {
    fn username_of(&self, id: &str) -> Option<String>;
    fn role_name_of(&self, id: &str) -> Option<String>;
    fn emoji_name_of(&self, id: &str) -> Option<String>;
}

/// A reference at the start of `text` (`<@id>`, `<@&id>`, `<:id>`, as `TAG_REFERENCE` and
/// `EMOJI_REFERENCE_SOURCE` read them), and how long it is.
fn reference_at(text: &str) -> Option<(PickTarget, usize)> {
    fn uuid_like(id: &str, strict: bool) -> bool {
        id.len() == 36
            && id.bytes().enumerate().all(|(at, byte)| {
                if strict && matches!(at, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit() || (!strict && byte == b'-')
                }
            })
    }
    let (kind, id_at, strict) = if text.starts_with("<@&") {
        (PickKind::Role, 3, false)
    } else if text.starts_with("<@") {
        (PickKind::User, 2, false)
    } else if text.starts_with("<:") {
        (PickKind::Emoji, 2, true)
    } else {
        return None;
    };
    let id = text.get(id_at..id_at + 36)?;
    (uuid_like(id, strict) && text[id_at + 36..].starts_with('>')).then(|| {
        (
            PickTarget {
                kind,
                id: id.to_owned(),
            },
            id_at + 37,
        )
    })
}

/// A sent message's text as a message box shows it: each tag as `@name` and each custom emoji
/// as `:name:`, a pick of what it named, so the text sent back unchanged is `content` again. A
/// reference to someone or something unknown is left as it was sent.
pub fn decode_picked(content: &str, names: &impl PickNames) -> PickedText {
    let mut held = PickedText::default();
    let mut at = 0;
    let mut from = 0;
    while let Some(found) = content[from..].find('<') {
        let start = from + found;
        let Some((target, length)) = reference_at(&content[start..]) else {
            from = start + 1;
            continue;
        };
        let name = match target.kind {
            PickKind::Emoji => names.emoji_name_of(&target.id),
            PickKind::Role => names.role_name_of(&target.id),
            PickKind::User => names.username_of(&target.id),
            PickKind::Channel | PickKind::Community | PickKind::Deployment => None,
        };
        from = start + length;
        let Some(name) = name else {
            continue;
        };
        let shown = match target.kind {
            PickKind::Emoji => format!(":{name}:"),
            PickKind::User
            | PickKind::Role
            | PickKind::Channel
            | PickKind::Community
            | PickKind::Deployment => format!("@{name}"),
        };
        held.text.push_str(&content[at..start]);
        held.picks.push(Picked {
            target,
            start: held.text.len(),
            end: held.text.len() + shown.len(),
        });
        held.text.push_str(&shown);
        at = from;
    }
    held.text.push_str(&content[at..]);
    held
}

/// The picks among `stored` that are whole, lie in `text` on its characters' edges, and do not
/// overlap, in order: for what was read from storage, where anything else (another version's
/// shape, a range past the text) is left out and its text stays text.
pub fn sound_picks(text: &str, mut stored: Vec<Picked>) -> Vec<Picked> {
    stored.retain(|pick| {
        pick.start < pick.end
            && pick.end <= text.len()
            && text.is_char_boundary(pick.start)
            && text.is_char_boundary(pick.end)
    });
    stored.sort_by_key(|pick| pick.start);
    let mut sound: Vec<Picked> = Vec::with_capacity(stored.len());
    for pick in stored {
        if pick.start >= sound.last().map_or(0, |last| last.end) {
            sound.push(pick);
        }
    }
    sound
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "01a0e95a-8b0f-75df-a00b-29a4f0b878d1";
    const B: &str = "01a0e95a-8b0f-75df-a00b-29a4f0b878d2";
    const E1: &str = "0190f0a0-0000-7000-8000-0000000000e1";
    const E2: &str = "0190f0a0-0000-7000-8000-0000000000e2";

    fn target(kind: PickKind, id: &str) -> PickTarget {
        PickTarget {
            kind,
            id: id.to_owned(),
        }
    }

    fn user(id: &str) -> PickTarget {
        target(PickKind::User, id)
    }

    enum Write<'a> {
        Typed(&'a str),
        Picked(&'a str, PickTarget),
    }

    /// Writes each part at the end, as picking from a list or typing does.
    fn write(parts: Vec<Write>) -> PickedText {
        let mut held = PickedText::default();
        for part in parts {
            let at = held.text.len();
            held = match part {
                Write::Typed(text) => retype(&held, &format!("{}{text}", held.text), None),
                Write::Picked(shown, target) => splice(&held, at, at, shown, Some(target), ""),
            };
        }
        held
    }

    fn plain(held: &PickedText) -> String {
        encode_picked(held, str::to_owned)
    }

    #[test]
    fn sends_two_picks_that_read_the_same_as_their_own_targets() {
        let held = write(vec![
            Write::Picked("@alice", user(A)),
            Write::Typed(" "),
            Write::Picked("@alice", user(B)),
            Write::Typed(" "),
            Write::Picked("@alice", target(PickKind::Role, A)),
        ]);
        assert_eq!(held.text, "@alice @alice @alice");
        assert_eq!(plain(&held), format!("<@{A}> <@{B}> <@&{A}>"));
    }

    #[test]
    fn carries_a_pick_past_edits_and_ends_it_once_its_own_text_is_edited() {
        let held = write(vec![
            Write::Typed("hi "),
            Write::Picked("@alice", user(A)),
            Write::Typed(" there"),
        ]);
        let before = retype(&held, "oh hi @alice there", None);
        assert_eq!((before.picks[0].start, before.picks[0].end), (6, 12));
        assert_eq!(plain(&before), format!("oh hi <@{A}> there"));
        let held = write(vec![
            Write::Picked("@alice", user(A)),
            Write::Typed(" and "),
            Write::Picked("@bob", user(B)),
        ]);
        for next in [
            "@alce and @bob",
            "@alicia and @bob",
            "@ali ce and @bob",
            " and @bob",
        ] {
            let edited = retype(&held, next, None);
            assert_eq!(
                edited
                    .picks
                    .iter()
                    .map(|p| p.target.id.as_str())
                    .collect::<Vec<_>>(),
                [B]
            );
        }
        assert!(retype(&held, "@alib", None).picks.is_empty());
    }

    #[test]
    fn keeps_a_pick_that_text_is_written_beside_in_any_script() {
        let held = write(vec![Write::Picked("@kate", user(A))]);
        assert_eq!(
            plain(&retype(&held, "@kateさん", None)),
            format!("<@{A}>さん")
        );
        assert_eq!(plain(&retype(&held, "(@kate", None)), format!("(<@{A}>"));
        // Characters that share their first bytes are told apart whole.
        let held = write(vec![Write::Typed("é"), Write::Picked("@kate", user(A))]);
        assert_eq!(plain(&retype(&held, "è@kate", None)), format!("è<@{A}>"));
    }

    #[test]
    fn places_an_edit_by_the_caret_where_the_texts_alone_do_not_say() {
        let held = write(vec![Write::Picked("@anna", user(A))]);
        assert!(retype(&held, "@annaa", Some(5)).picks.is_empty());
        assert_eq!(retype(&held, "@annaa", Some(6)).picks.len(), 1);
        let blob = write(vec![Write::Picked(":blob:", target(PickKind::Emoji, E1))]);
        let typed = retype(&blob, "::blob:", Some(1));
        assert_eq!((typed.picks[0].start, typed.picks[0].end), (1, 7));
        let guessed = retype(&blob, "::blob:", None);
        assert_eq!((guessed.picks[0].start, guessed.picks[0].end), (1, 7));
        let doubted = retype(&held, "x @anna", Some(1));
        assert_eq!((doubted.picks[0].start, doubted.picks[0].end), (2, 7));
        assert!(retype(&held, "x @anna", Some(7)).picks.is_empty());
    }

    #[test]
    fn writes_a_completion_over_what_was_typed_moving_the_picks_after_it() {
        let held = write(vec![
            Write::Typed("@al and "),
            Write::Picked("@bob", user(B)),
        ]);
        let picked = splice(&held, 0, 3, "@alice", Some(user(A)), " ");
        assert_eq!(picked.text, "@alice  and @bob");
        assert_eq!(plain(&picked), format!("<@{A}>  and <@{B}>"));
    }

    #[test]
    fn leaves_a_commands_picks_as_written_and_trims_as_sent() {
        let held = write(vec![
            Write::Picked("#general", target(PickKind::Channel, A)),
            Write::Typed(" "),
            Write::Picked("@alice", user(B)),
        ]);
        assert_eq!(plain(&held), format!("#general <@{B}>"));
        let held = write(vec![
            Write::Typed("  "),
            Write::Picked("@alice", user(A)),
            Write::Typed(" hi \n"),
        ]);
        let trimmed = trim_picked(&held);
        assert_eq!(trimmed.text, "@alice hi");
        assert_eq!((trimmed.picks[0].start, trimmed.picks[0].end), (0, 6));
    }

    struct Names;

    impl PickNames for Names {
        fn username_of(&self, id: &str) -> Option<String> {
            (id.eq_ignore_ascii_case(A) || id == B).then(|| "alice".to_owned())
        }

        fn role_name_of(&self, id: &str) -> Option<String> {
            (id == A).then(|| "alice".to_owned())
        }

        fn emoji_name_of(&self, id: &str) -> Option<String> {
            (id == E1).then(|| "blob".to_owned())
        }
    }

    #[test]
    fn reads_a_sent_message_back_as_it_was_written_and_sends_it_back_the_same() {
        let sent = format!("<@{A}> <@{B}> <@&{A}> <:{E1}> @alice :blob: <@&{B}> <:{E2}> `<@{A}>`");
        let decoded = decode_picked(&sent, &Names);
        assert_eq!(
            decoded.text,
            format!("@alice @alice @alice :blob: @alice :blob: <@&{B}> <:{E2}> `@alice`")
        );
        assert_eq!(decoded.picks.len(), 5);
        assert_eq!(plain(&trim_picked(&decoded)), sent);
        let edited = retype(
            &decoded,
            &decoded.text.replace(" :blob: <", " hello <"),
            None,
        );
        assert_eq!(plain(&edited), sent.replace(" :blob: <", " hello <"));
        let upper = format!("<@{}>", A.to_uppercase());
        assert_eq!(plain(&decode_picked(&upper, &Names)), upper);
    }

    #[test]
    fn takes_from_storage_only_picks_that_are_whole_in_the_text_and_apart() {
        let pick = |id: &str, start, end| Picked {
            target: user(id),
            start,
            end,
        };
        let sound = sound_picks(
            "@alice @bob",
            vec![
                pick(B, 7, 11),
                pick(A, 0, 6),
                pick(A, 4, 8),
                pick(A, 9, 40),
                pick(A, 3, 3),
            ],
        );
        assert_eq!(sound, vec![pick(A, 0, 6), pick(B, 7, 11)]);
        // A range that cuts a character in two is not a pick of it.
        assert!(sound_picks("é", vec![pick(A, 0, 1)]).is_empty());
    }
}
