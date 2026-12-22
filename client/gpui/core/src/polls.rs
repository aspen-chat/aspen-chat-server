//! What a poll's card and its closing announcement decide, as `poll.ts` and `usePollNow.ts` decide
//! it: the answers a poll offers and the indexes votes name them by, its outcome, whether it is
//! open on its server's clock, its time left, and each answer's share. The tally is the poll
//! record's `results`, which the deployment republishes on every vote; nothing here counts votes.

use crate::i18n::tr;
use aspen_wire::UserId;
use aspen_wire::message_enum::Poll;
use aspen_wire::poll::{PollOption, PollWriteIn};
use std::time::Duration;

/// One answer a poll offers, at the index votes name it by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub index: u32,
    pub label: String,
    pub emoji: Option<String>,
    /// Whether a voter wrote it in, rather than the poll's creator listing it.
    pub write_in: bool,
    /// Who wrote it in, when the poll says: never on an anonymous poll.
    pub written_by: Option<UserId>,
}

impl Choice {
    /// The answer as prose: its emoji, when it has one, then its label.
    pub fn name(&self) -> String {
        name_of(&self.label, self.emoji.as_deref())
    }
}

/// An option as prose: its emoji, when it has one, then its label (`optionName`).
pub fn option_name(option: &PollOption) -> String {
    name_of(&option.label, option.emoji.as_deref())
}

fn name_of(label: &str, emoji: Option<&str>) -> String {
    match emoji {
        Some(emoji) => format!("{emoji} {label}"),
        None => label.to_owned(),
    }
}

/// What the write-in `written` is called: what was written, or, by someone `silenced`
/// (`RecordStore::silenced`), that it is a blocked person's. A poll that does not say who wrote
/// it in, as an anonymous one does not, shows it whoever wrote it.
fn write_in_label(written: &PollWriteIn, silenced: impl Fn(UserId) -> bool) -> String {
    if written.written_by.is_some_and(silenced) {
        tr::blocking::blocked_answer()
    } else {
        written.label.clone()
    }
}

/// Every answer a poll offers: its creator's options, then the standing write-ins, those by
/// someone `silenced` without what they wrote. Write-ins number on from the options, and a
/// removed one keeps its index, so the indexes can skip.
pub fn choices(poll: &Poll, silenced: impl Fn(UserId) -> bool) -> Vec<Choice> {
    let listed = poll.options.iter().enumerate().map(|(at, option)| Choice {
        index: index_of(at),
        label: option.label.clone(),
        emoji: option.emoji.clone(),
        write_in: false,
        written_by: None,
    });
    let written = poll
        .write_ins
        .iter()
        .enumerate()
        .filter_map(|(at, written)| {
            written.as_ref().map(|written| Choice {
                index: index_of(poll.options.len() + at),
                label: write_in_label(written, &silenced),
                emoji: None,
                write_in: true,
                written_by: written.written_by,
            })
        });
    listed.chain(written).collect()
}

/// An answer's place as votes name it. A poll holds at most a few dozen answers
/// (`pollMaxOptions` and `pollWriteIns`), far inside a `u32`.
fn index_of(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

/// The answer at `index`, an option or a standing write-in, as prose; `None` for a removed
/// write-in or an index past the end (`choiceAt`). A write-in by someone `silenced` is named as
/// [`choices`] labels it.
pub fn choice_name(poll: &Poll, index: u32, silenced: impl Fn(UserId) -> bool) -> Option<String> {
    let index = usize::try_from(index).ok()?;
    match poll.options.get(index) {
        Some(option) => Some(option_name(option)),
        None => poll
            .write_ins
            .get(index - poll.options.len())?
            .as_ref()
            .map(|written| write_in_label(written, silenced)),
    }
}

/// How a closed poll came out, as its announcement describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    NoVotes,
    Winner { option: u32, count: u32 },
    Tie { options: Vec<u32>, count: u32 },
}

/// The outcome of a poll from its tally: the answer with the most votes, or every answer tied
/// for it.
pub fn outcome(poll: &Poll) -> Outcome {
    let most = poll.results.iter().map(|r| r.count).max().unwrap_or(0);
    if most == 0 {
        return Outcome::NoVotes;
    }
    let leaders: Vec<u32> = poll
        .results
        .iter()
        .enumerate()
        .filter(|(_, result)| result.count == most)
        .map(|(at, _)| index_of(at))
        .collect();
    match leaders.as_slice() {
        [option] => Outcome::Winner {
            option: *option,
            count: most,
        },
        _ => Outcome::Tie {
            options: leaders,
            count: most,
        },
    }
}

/// The announcement of a closed poll's result, from its final tally, in the shown language,
/// a write-in by someone `silenced` named as [`choices`] labels it.
pub fn outcome_text(poll: &Poll, silenced: impl Fn(UserId) -> bool) -> String {
    let named = |index: u32| choice_name(poll, index, &silenced).unwrap_or_default();
    match outcome(poll) {
        Outcome::NoVotes => tr::poll::no_votes(),
        Outcome::Winner { option, count } => tr::poll::winner(named(option), count),
        Outcome::Tie { options, count } => tr::poll::tie(
            options
                .into_iter()
                .map(named)
                .collect::<Vec<_>>()
                .join(", "),
            count,
        ),
    }
}

/// Whether votes are still taken at `now_ms`, a reading of the poll's server's clock: until it
/// is closed, while `closesAt` is ahead of it.
pub fn is_open(poll: &Poll, now_ms: i64) -> bool {
    poll.closed_at.is_none() && poll.closes_at.timestamp_millis() > now_ms
}

/// Whole days, hours, minutes, and seconds left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeLeft {
    pub days: i64,
    pub hours: i64,
    pub minutes: i64,
    pub seconds: i64,
}

/// What is left until `closes_at_ms` from `now_ms`, all zero once it has passed.
pub fn time_left(closes_at_ms: i64, now_ms: i64) -> TimeLeft {
    let total = (closes_at_ms - now_ms).max(0) / 1000;
    TimeLeft {
        days: total / 86_400,
        hours: total % 86_400 / 3600,
        minutes: total % 3600 / 60,
        seconds: total % 60,
    }
}

/// The time left in the largest two units that apply, in the shown language.
pub fn remaining_text(closes_at_ms: i64, now_ms: i64) -> String {
    let left = time_left(closes_at_ms, now_ms);
    if left.days > 0 {
        tr::poll::remaining::days(left.days, left.hours)
    } else if left.hours > 0 {
        tr::poll::remaining::hours(left.hours, left.minutes)
    } else if left.minutes > 0 {
        tr::poll::remaining::minutes(left.minutes, left.seconds)
    } else {
        tr::poll::remaining::seconds(left.seconds)
    }
}

/// Every vote cast on the poll, the sum of its tally.
pub fn total_votes(poll: &Poll) -> u64 {
    poll.results.iter().map(|r| u64::from(r.count)).sum()
}

/// The share of the votes cast that answer `index` holds, in whole percent, for its bar.
pub fn share_percent(poll: &Poll, index: u32) -> u32 {
    let total = total_votes(poll);
    let count = usize::try_from(index)
        .ok()
        .and_then(|at| poll.results.get(at))
        .map_or(0, |result| u64::from(result.count));
    if total == 0 {
        return 0;
    }
    // Rounded half up, as `Math.round` rounds a share, which is never negative.
    u32::try_from((count * 200 + total) / (total * 2)).unwrap_or(100)
}

/// How many milliseconds from `now_ms` until [`remaining_text`] reads otherwise: as the least
/// unit it shows next falls a whole step (an hour while days are shown, a minute while hours are,
/// else a second), and as the poll closes. `None` once `closes_at_ms` has passed.
pub fn remaining_text_changes_in(closes_at_ms: i64, now_ms: i64) -> Option<i64> {
    let left = closes_at_ms - now_ms;
    if left <= 0 {
        return None;
    }
    let shown = time_left(closes_at_ms, now_ms);
    let step: i64 = if shown.days > 0 {
        3_600_000
    } else if shown.hours > 0 {
        60_000
    } else {
        1_000
    };
    // The text reads whole units of what is left, rounded down: it changes the moment what is
    // left falls below the next whole step, one millisecond past a time left that is a step's.
    Some(left % step + 1)
}

/// When a card showing the poll is drawn again to keep its time left current, from `now_ms` on
/// its server's clock: every second in its last hour, when seconds are shown, and every minute
/// before that; never once it is closed.
pub fn refresh_after(poll: &Poll, now_ms: i64) -> Option<Duration> {
    if !is_open(poll, now_ms) {
        return None;
    }
    let last_hour = poll.closes_at.timestamp_millis() - now_ms < 3_600_000;
    Some(Duration::from_secs(if last_hour { 1 } else { 60 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::poll::{PollOptionResult, PollWriteIn};
    use serde_json::json;

    fn at(time: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(time)
            .unwrap()
            .timestamp_millis()
    }

    fn user(n: u8) -> UserId {
        serde_json::from_value(json!(format!("00000000-0000-7000-8000-0000000000{n:02}"))).unwrap()
    }

    /// Nobody is blocked.
    fn nobody(_: UserId) -> bool {
        false
    }

    fn poll(counts: &[u32]) -> Poll {
        serde_json::from_value(json!({
            "id": "00000000-0000-7000-8000-000000000001",
            "channelId": "00000000-0000-7000-8000-000000000002",
            "messageId": "00000000-0000-7000-8000-000000000003",
            "createdBy": "00000000-0000-7000-8000-000000000004",
            "createdAt": "2026-09-25T12:00:00Z",
            "closesAt": "2026-09-25T13:00:00Z",
            "closedAt": null,
            "question": "q",
            "options": counts.iter().enumerate().map(|(i, _)| json!({ "label": format!("o{i}") })).collect::<Vec<_>>(),
            "multipleChoice": false,
            "allowWriteIns": false,
            "writeIns": [],
            "anonymous": true,
            "results": counts.iter().map(|count| json!({ "count": count, "voters": null })).collect::<Vec<_>>(),
        }))
        .unwrap()
    }

    #[test]
    fn write_ins_follow_the_options_keeping_the_indexes_of_removed_ones() {
        let mut tacos = poll(&[1, 0, 3, 0, 2]);
        tacos.options.truncate(2);
        tacos.write_ins = vec![
            Some(PollWriteIn {
                label: "Tacos".into(),
                written_by: Some(user(9)),
            }),
            None,
            Some(PollWriteIn {
                label: "Curry".into(),
                written_by: None,
            }),
        ];
        let listed: Vec<(u32, String, bool, Option<UserId>)> = choices(&tacos, nobody)
            .into_iter()
            .map(|c| (c.index, c.label, c.write_in, c.written_by))
            .collect();
        assert_eq!(
            listed,
            vec![
                (0, "o0".into(), false, None),
                (1, "o1".into(), false, None),
                (2, "Tacos".into(), true, Some(user(9))),
                (4, "Curry".into(), true, None),
            ]
        );
        assert_eq!(choice_name(&tacos, 3, nobody), None);
        assert_eq!(choice_name(&tacos, 5, nobody), None);
        assert_eq!(outcome_text(&tacos, nobody), tr::poll::winner("Tacos", 3));

        // By someone blocked, it is named so everywhere, and still counted.
        let writer = |id: UserId| id == user(9);
        let blocked = tr::blocking::blocked_answer();
        assert_eq!(choices(&tacos, writer)[2].label, blocked);
        assert_eq!(choice_name(&tacos, 2, writer), Some(blocked.clone()));
        assert_eq!(choice_name(&tacos, 4, writer), Some("Curry".into()));
        assert_eq!(outcome_text(&tacos, writer), tr::poll::winner(blocked, 3));
    }

    #[test]
    fn reports_a_winner_a_tie_or_no_votes() {
        assert_eq!(outcome(&poll(&[0, 0])), Outcome::NoVotes);
        assert_eq!(outcome(&poll(&[])), Outcome::NoVotes);
        assert_eq!(
            outcome(&poll(&[1, 3, 2])),
            Outcome::Winner {
                option: 1,
                count: 3
            }
        );
        assert_eq!(
            outcome(&poll(&[2, 2, 1])),
            Outcome::Tie {
                options: vec![0, 1],
                count: 2
            }
        );
        assert_eq!(outcome_text(&poll(&[0, 0]), nobody), tr::poll::no_votes());
        assert_eq!(
            outcome_text(&poll(&[2, 2, 1]), nobody),
            tr::poll::tie("o0, o1", 2)
        );
    }

    #[test]
    fn the_time_left_reads_otherwise_as_its_least_unit_falls() {
        let closes = at("2026-12-22T12:00:00Z");
        let changes = |now: &str| remaining_text_changes_in(closes, at(now));
        // 1 d 2 h 30 m left: hours are the least unit shown, which falls in 30 minutes.
        assert_eq!(changes("2026-12-21T09:30:00Z"), Some(1_800_001));
        // 23 h 58 m 30 s: minutes, falling in 30 seconds.
        assert_eq!(changes("2026-12-21T12:01:30Z"), Some(30_001));
        // Exactly 23 h 58 m: one millisecond more and it reads 23 h 57 m.
        assert_eq!(changes("2026-12-21T12:02:00Z"), Some(1));
        // 59 m 59.5 s: seconds.
        let near = closes - 3_599_500;
        assert_eq!(remaining_text_changes_in(closes, near), Some(501));
        for now in [near, closes - 60_000, closes - 1_500] {
            let next = now + remaining_text_changes_in(closes, now).unwrap();
            assert_ne!(
                remaining_text(closes, now),
                remaining_text(closes, next),
                "{now}"
            );
            assert_eq!(
                remaining_text(closes, now),
                remaining_text(closes, next - 1),
                "{now}"
            );
        }
        assert_eq!(remaining_text_changes_in(closes, closes), None);
        assert_eq!(remaining_text_changes_in(closes, closes + 5), None);
    }

    #[test]
    fn is_open_until_the_deadline_or_a_close() {
        let before = at("2026-09-25T12:59:59Z");
        assert!(is_open(&poll(&[]), before));
        assert!(!is_open(&poll(&[]), at("2026-09-25T13:00:00Z")));
        let mut closed = poll(&[]);
        closed.closed_at = Some("2026-09-25T12:30:00Z".parse().unwrap());
        assert!(!is_open(&closed, before));
    }

    #[test]
    fn breaks_the_time_left_into_units_and_never_goes_negative() {
        let closes = at("2026-09-27T14:30:05Z");
        assert_eq!(
            time_left(closes, at("2026-09-25T12:00:00Z")),
            TimeLeft {
                days: 2,
                hours: 2,
                minutes: 30,
                seconds: 5
            }
        );
        assert_eq!(
            time_left(closes, at("2026-09-28T00:00:00Z")),
            TimeLeft {
                days: 0,
                hours: 0,
                minutes: 0,
                seconds: 0
            }
        );
        assert_eq!(
            remaining_text(closes, at("2026-09-25T12:00:00Z")),
            tr::poll::remaining::days(2, 2)
        );
        assert_eq!(
            remaining_text(closes, at("2026-09-27T14:29:00Z")),
            tr::poll::remaining::minutes(1, 5)
        );
        assert_eq!(
            remaining_text(closes, at("2026-09-28T00:00:00Z")),
            tr::poll::remaining::seconds(0)
        );
    }

    #[test]
    fn names_an_option_by_its_emoji_and_label() {
        let pizza = PollOption {
            label: "Pizza".into(),
            emoji: Some("🍕".into()),
        };
        let sushi = PollOption {
            label: "Sushi".into(),
            emoji: None,
        };
        assert_eq!(option_name(&pizza), "🍕 Pizza");
        assert_eq!(option_name(&sushi), "Sushi");
    }

    #[test]
    fn gives_each_answer_its_share_of_the_votes_cast() {
        assert_eq!(share_percent(&poll(&[1, 3]), 1), 75);
        assert_eq!(share_percent(&poll(&[0, 0]), 0), 0);
        assert_eq!(share_percent(&poll(&[1, 1, 1]), 0), 33);
        assert_eq!(share_percent(&poll(&[1, 2, 5]), 1), 25);
        // Half a percent rounds up, as `Math.round` does.
        assert_eq!(share_percent(&poll(&[1, 199]), 0), 1);
        assert_eq!(share_percent(&poll(&[1, 1]), 7), 0);
        let mut voted = poll(&[4]);
        voted.results[0] = PollOptionResult {
            count: 4,
            voters: Some(vec![user(1)]),
        };
        assert_eq!(share_percent(&voted, 0), 100);
    }

    #[test]
    fn a_card_is_drawn_again_each_second_in_its_last_hour_and_each_minute_before() {
        let open = poll(&[]);
        assert_eq!(
            refresh_after(&open, at("2026-09-25T12:00:00Z")),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            refresh_after(&open, at("2026-09-25T12:00:01Z")),
            Some(Duration::from_secs(1))
        );
        assert_eq!(refresh_after(&open, at("2026-09-25T13:00:00Z")), None);
    }
}
