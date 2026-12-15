//! Runs of one author's messages drawn as a group: the first with the author's picture, name,
//! and time, the rest under it with none of them. A message continues the group before it when
//! it is by the same author, on the same day, within [`GROUP_SPAN_MS`] of the group's first
//! message, nothing stands between them (`break_before`: the New Messages line, a run of blocked
//! messages, the line above a reply showing what it answers), neither stands alone (notices,
//! calls, closed polls, thread echoes, commands, warnings), and the group's estimated height with
//! it stays within the most it may take. The TypeScript client's `messageGroups.ts`, whose tests
//! these tests repeat.
//!
//! Heights are estimated from what the messages hold ([`estimate_height`]), never measured, so a
//! group is the same however its pictures load.
//!
//! Groups are worked out oldest first, so where one begins depends on the messages before it;
//! read alone, a page of older history arriving above the view could move every boundary below
//! it, into the view. So a message keeps what it was decided to be (`decided`) for as long as its
//! place allows: a continuation stays one while the message before it is still its author's with
//! nothing between, and a message that began a group still begins one. Only messages not yet
//! decided are decided by the rules.

use aspen_wire::message::MessageKind;
use aspen_wire::{MessageId, UserId};
use std::collections::{HashMap, HashSet};

/// Whether a message of `kind` is drawn with its header always, in a group of its own: only
/// what people write (`standard` and `poll`) runs on from the message before. A notice stands
/// alone, as does a command's answer, a warning, and an echo, which names the thread it came from.
pub fn stands_alone(kind: MessageKind) -> bool {
    match kind {
        MessageKind::Standard | MessageKind::Poll => false,
        MessageKind::PollClosed
        | MessageKind::Command
        | MessageKind::ThreadEcho
        | MessageKind::Call
        | MessageKind::MissedCall
        | MessageKind::MemberJoined
        | MessageKind::CommunityGrew
        | MessageKind::Warning => true,
        // A kind a newer deployment added may be a notice, so it is not run on from another.
        MessageKind::Unrecognized => true,
    }
}

/// The longest a group spans, from its first message to its last.
pub const GROUP_SPAN_MS: i64 = 30 * 60 * 1000;
/// The share of the list's height a group may take at most, as estimated.
pub const GROUP_HEIGHT_SHARE: f32 = 0.75;
/// The estimated height a group's header (the name and time) adds to its first message.
const HEADER_PX: f32 = 24.0;

/// One message as grouping sees it.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: MessageId,
    pub author: UserId,
    /// When it was sent, in milliseconds since the epoch.
    pub at: i64,
    /// Whether it is drawn with its header always, in a group of its own.
    pub alone: bool,
    /// Its estimated height without a header, in logical pixels.
    pub height: f32,
    /// Whether something drawn just above it ends any group there.
    pub break_before: bool,
}

struct Group {
    author: UserId,
    start: i64,
    last: i64,
    height: f32,
    alone: bool,
}

/// The messages of `messages`, oldest first, that continue the group before them, given the most
/// a group may take, `max_height` (none when it is not positive). A message taller than that
/// alone still begins a group of its own. `decided` holds what each message was decided to be
/// before, true for a continuation, which is kept where its place still allows it, and is given
/// what each is decided to be now. `day` names the reader's local day of a moment: two moments
/// on the same day name the same number.
pub fn continuations(
    messages: &[Candidate],
    max_height: f32,
    decided: &mut HashMap<MessageId, bool>,
    day: &dyn Fn(i64) -> i64,
) -> HashSet<MessageId> {
    let mut continuing = HashSet::new();
    let mut group: Option<Group> = None;
    for message in messages {
        // Whether it may continue the group at all: the same author's, with nothing between.
        let may = group.as_ref().is_some_and(|group| {
            !message.break_before
                && !message.alone
                && !group.alone
                && message.author == group.author
        });
        let continues = match decided.get(&message.id) {
            Some(before) => *before && may,
            None => {
                may && group.as_ref().is_some_and(|group| {
                    message.at - group.start <= GROUP_SPAN_MS
                        && day(group.last) == day(message.at)
                        && (max_height <= 0.0 || group.height + message.height <= max_height)
                })
            }
        };
        decided.insert(message.id, continues);
        match group.as_mut() {
            Some(group) if continues => {
                continuing.insert(message.id);
                group.last = message.at;
                group.height += message.height;
            }
            _ => {
                group = Some(Group {
                    author: message.author,
                    start: message.at,
                    last: message.at,
                    height: HEADER_PX + message.height,
                    alone: message.alone,
                });
            }
        }
    }
    continuing
}

/// How the list sets text, for estimating heights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextMetrics {
    /// The width of a message's column, beside the picture, in logical pixels.
    pub column: f32,
    /// The height of a line of message text.
    pub line_height: f32,
    /// The width of an average narrow character; a wide one (CJK, emoji) counts twice.
    pub char_width: f32,
}

/// A picture or video a message shows, at its own size where known.
#[derive(Debug, Clone, Copy, Default)]
pub struct Picture {
    pub width: Option<f32>,
    pub height: Option<f32>,
}

/// What a message holds, as far as its height goes.
#[derive(Debug, Clone, Default)]
pub struct Contents<'a> {
    pub content: &'a str,
    pub pictures: Vec<Picture>,
    /// How many of its files are drawn as a file's row rather than a picture.
    pub files: usize,
    /// How many link previews it shows as cards.
    pub cards: usize,
    pub poll: bool,
    pub reactions: bool,
    pub thread: bool,
    /// Whether it is a reply, with a line above it showing what it answers.
    pub reply: bool,
}

/// The tallest a picture is drawn inline.
const PICTURE_MAX_PX: f32 = 320.0;
/// A picture of unknown size, as its placeholder keeps.
const PICTURE_UNKNOWN_PX: f32 = 192.0;
const FILE_PX: f32 = 56.0;
const CARD_PX: f32 = 110.0;
const POLL_PX: f32 = 220.0;
/// A row of reaction chips, or a thread's summary.
const STRIP_PX: f32 = 32.0;
/// The line above a reply.
const REPLY_PX: f32 = 22.0;
/// The padding and gap around a message in a group.
const ROW_PX: f32 = 8.0;

/// A message's height without its header, estimated from what it holds and how `metrics` sets
/// it: its text wrapped at the column's width, line by line, and each thing below the text at
/// the size it is drawn.
pub fn estimate_height(contents: &Contents<'_>, metrics: TextMetrics) -> f32 {
    let per_line = (metrics.column / metrics.char_width).floor().max(1.0);
    let mut lines = 0.0;
    if !contents.content.is_empty() {
        for line in contents.content.split('\n') {
            lines += (text_width(line) / per_line).ceil().max(1.0);
        }
    }
    let mut height = ROW_PX + lines * metrics.line_height;
    for picture in &contents.pictures {
        height += picture_height(*picture, metrics.column);
    }
    height += contents.files as f32 * FILE_PX + contents.cards as f32 * CARD_PX;
    for (holds, px) in [
        (contents.poll, POLL_PX),
        (contents.reactions, STRIP_PX),
        (contents.thread, STRIP_PX),
        (contents.reply, REPLY_PX),
    ] {
        if holds {
            height += px;
        }
    }
    height
}

/// How tall a picture is drawn: at its proportions, within the column and [`PICTURE_MAX_PX`].
fn picture_height(picture: Picture, column: f32) -> f32 {
    match (picture.width, picture.height) {
        (Some(width), Some(height)) if width > 0.0 && height > 0.0 => {
            let drawn_width = width.min(column).min(PICTURE_MAX_PX * width / height);
            drawn_width * height / width
        }
        _ => PICTURE_UNKNOWN_PX,
    }
}

/// A line's width in narrow characters: CJK and other wide characters count as two.
fn text_width(line: &str) -> f32 {
    line.chars()
        .map(|char| if u32::from(char) >= 0x2e80 { 2.0 } else { 1.0 })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60 * 1000;
    /// Noon of some day, and that day as a number, for a reader at UTC.
    const NOON: i64 = 1_791_288_000_000;

    fn utc_day(at: i64) -> i64 {
        at.div_euclid(24 * 60 * MINUTE)
    }

    fn id(name: &str) -> MessageId {
        let n = u128::from(name.as_bytes()[0]);
        MessageId(uuid::Uuid::from_u128(n))
    }

    fn author(name: &str) -> UserId {
        UserId(uuid::Uuid::from_u128(u128::from(name.as_bytes()[0]) << 64))
    }

    fn message(name: &str, by: &str, minutes: i64) -> Candidate {
        Candidate {
            id: id(name),
            author: author(by),
            at: NOON + minutes * MINUTE,
            alone: false,
            height: 40.0,
            break_before: false,
        }
    }

    fn grouped(messages: &[Candidate], max_height: f32) -> Vec<char> {
        grouped_keeping(messages, max_height, &mut HashMap::new())
    }

    fn grouped_keeping(
        messages: &[Candidate],
        max_height: f32,
        decided: &mut HashMap<MessageId, bool>,
    ) -> Vec<char> {
        let continuing = continuations(messages, max_height, decided, &utc_day);
        let mut names: Vec<char> = messages
            .iter()
            .filter(|message| continuing.contains(&message.id))
            .map(|message| char::from(message.id.0.as_u128() as u8))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn one_authors_run_groups_and_another_author_starts_again() {
        let messages = [
            message("a", "ann", 0),
            message("b", "ann", 1),
            message("c", "bob", 2),
            message("d", "ann", 3),
        ];
        assert_eq!(grouped(&messages, 0.0), ['b']);
    }

    #[test]
    fn a_group_spans_at_most_thirty_minutes_from_its_first_message() {
        let messages = [
            message("a", "ann", 0),
            message("b", "ann", 20),
            message("c", "ann", 31),
        ];
        assert_eq!(grouped(&messages, 0.0), ['b']);
    }

    #[test]
    fn a_new_day_starts_again() {
        let late = NOON + (11 * 60 + 55) * MINUTE;
        let mut a = message("a", "ann", 0);
        a.at = late;
        let mut b = message("b", "ann", 0);
        b.at = late + 10 * MINUTE;
        assert!(grouped(&[a, b], 0.0).is_empty());
    }

    #[test]
    fn only_what_people_write_runs_on() {
        assert!(!stands_alone(MessageKind::Standard));
        assert!(!stands_alone(MessageKind::Poll));
        for kind in [
            MessageKind::PollClosed,
            MessageKind::Command,
            MessageKind::ThreadEcho,
            MessageKind::Call,
            MessageKind::MissedCall,
            MessageKind::MemberJoined,
            MessageKind::CommunityGrew,
            MessageKind::Warning,
        ] {
            assert!(stands_alone(kind), "{kind:?}");
        }
    }

    #[test]
    fn a_break_and_a_message_standing_alone_start_again() {
        let mut b = message("b", "ann", 1);
        b.break_before = true;
        let mut c = message("c", "ann", 2);
        c.alone = true;
        let messages = [
            message("a", "ann", 0),
            b,
            c,
            message("d", "ann", 3),
            message("e", "ann", 4),
        ];
        assert_eq!(grouped(&messages, 0.0), ['e']);
    }

    #[test]
    fn a_group_starts_again_before_outgrowing_its_share_of_the_list() {
        let messages: Vec<Candidate> = ["a", "b", "c", "d"]
            .iter()
            .enumerate()
            .map(|(at, name)| Candidate {
                height: 100.0,
                ..message(name, "ann", at as i64)
            })
            .collect();
        // The header's 24px and two messages fit in 250; a third would not.
        assert_eq!(grouped(&messages, 250.0), ['b', 'd']);
    }

    #[test]
    fn what_each_message_was_decided_to_be_is_kept_as_older_messages_arrive_above() {
        let mut decided = HashMap::new();
        let later: Vec<Candidate> = ["c", "d", "e"]
            .iter()
            .enumerate()
            .map(|(n, name)| message(name, "ann", 20 + n as i64 * 6))
            .collect();
        assert_eq!(grouped_keeping(&later, 0.0, &mut decided), ['d', 'e']);
        // Read alone, "c" would now continue "a"'s group, and the thirty minutes would end it at
        // "e"; kept, the groups already drawn stay as they were.
        let mut all = vec![message("a", "ann", 0), message("b", "ann", 10)];
        all.extend(later);
        assert_eq!(grouped_keeping(&all, 0.0, &mut decided), ['b', 'd', 'e']);
    }

    #[test]
    fn a_kept_continuation_goes_once_the_message_before_it_is_not_its_authors() {
        let mut decided = HashMap::new();
        grouped_keeping(
            &[message("a", "ann", 0), message("b", "ann", 1)],
            0.0,
            &mut decided,
        );
        let after = [message("x", "bob", 0), message("b", "ann", 1)];
        assert!(grouped_keeping(&after, 0.0, &mut decided).is_empty());
    }

    const METRICS: TextMetrics = TextMetrics {
        column: 400.0,
        line_height: 24.0,
        char_width: 8.0,
    };

    #[test]
    fn the_line_above_a_reply_is_counted() {
        let reply = Contents {
            content: "x",
            reply: true,
            ..Contents::default()
        };
        assert_eq!(estimate_height(&reply, METRICS), 8.0 + 24.0 + 22.0);
    }

    #[test]
    fn text_wraps_at_the_columns_width_line_by_line() {
        let text = |content: &str| {
            estimate_height(
                &Contents {
                    content,
                    ..Contents::default()
                },
                METRICS,
            )
        };
        // Fifty narrow characters fit a line; a hundred and one take three.
        assert_eq!(text(&"x".repeat(101)), 8.0 + 3.0 * 24.0);
        assert_eq!(text("a\nb"), 8.0 + 2.0 * 24.0);
        // Wide characters take twice the room.
        assert_eq!(text(&"字".repeat(26)), 8.0 + 2.0 * 24.0);
    }

    #[test]
    fn pictures_are_drawn_within_the_column_and_their_limit_at_their_proportions() {
        let picture = |width: f32, height: f32| {
            estimate_height(
                &Contents {
                    pictures: vec![Picture {
                        width: Some(width),
                        height: Some(height),
                    }],
                    ..Contents::default()
                },
                METRICS,
            )
        };
        assert_eq!(picture(800.0, 400.0), 8.0 + 200.0);
        assert_eq!(picture(400.0, 1600.0), 8.0 + 320.0);
    }
}
