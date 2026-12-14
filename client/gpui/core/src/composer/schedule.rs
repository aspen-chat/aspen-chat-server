//! The times a message may be scheduled for, and the ones the schedule dialog offers outright
//! (`scheduleTimes.ts`). The bounds are the deployment's (`Limits`), so the form refuses what
//! the server would. Times are epoch milliseconds; the reader's clock is given as their time
//! zone's offset from UTC at a moment (`offset`, seconds east), as the platform says it then,
//! so a choice across a change of daylight saving lands on the hour the reader means.
//! `spec/schedule_time_vectors.json` holds this to the TypeScript client.

use crate::i18n::tr;
use aspen_wire::limits::Limits;
use chrono::{DateTime, Datelike, Duration, NaiveDateTime, NaiveTime, Timelike};

/// The hour of the morning the dialog's "morning" choices mean, on the reader's own clock.
const MORNING_HOUR: u32 = 9;
const HOUR_MS: i64 = 60 * 60 * 1000;
const YEAR_SECONDS: u32 = 365 * 86_400;

/// A time offered outright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickTime {
    InAnHour,
    Tomorrow,
    NextMonday,
}

impl QuickTime {
    /// What the dialog calls it.
    pub fn label(self) -> String {
        match self {
            QuickTime::InAnHour => tr::scheduled::in_an_hour(),
            QuickTime::Tomorrow => tr::scheduled::tomorrow(),
            QuickTime::NextMonday => tr::scheduled::next_monday(),
        }
    }
}

/// `at_ms` as the reader's clock reads it.
pub fn local_date_time(at_ms: i64, offset: &impl Fn(i64) -> i32) -> NaiveDateTime {
    let shifted = at_ms + i64::from(offset(at_ms)) * 1000;
    DateTime::from_timestamp_millis(shifted)
        .unwrap_or_default()
        .naive_utc()
}

/// The moment the reader's clock reads as `local`: found by the offset of the moment it would
/// be at the offset of its own reading, which is right on either side of a change of daylight
/// saving.
pub fn moment_of(local: NaiveDateTime, offset: &impl Fn(i64) -> i32) -> i64 {
    let naive = local.and_utc().timestamp_millis();
    let guess = naive - i64::from(offset(naive)) * 1000;
    naive - i64::from(offset(guess)) * 1000
}

/// The times offered outright as of `now_ms`, on the reader's clock (`quickTimes`): an hour
/// from now (to the minute), tomorrow morning, and the coming Monday's morning, which is left
/// out when tomorrow is that Monday.
pub fn quick_times(now_ms: i64, offset: &impl Fn(i64) -> i32) -> Vec<(QuickTime, i64)> {
    let hour_on = now_ms + HOUR_MS;
    let hour_on_local = local_date_time(hour_on, offset);
    let seconds = i64::from(hour_on_local.time().second()) * 1000
        + i64::from(hour_on_local.and_utc().timestamp_subsec_millis());
    let in_an_hour = hour_on - seconds;
    let today = local_date_time(now_ms, offset).date();
    let morning = NaiveTime::from_hms_opt(MORNING_HOUR, 0, 0).expect("a time of day");
    let tomorrow = today + Duration::days(1);
    // Days until the next Monday, a week on when today is one.
    let from_sunday = i64::from(today.weekday().num_days_from_sunday());
    let until_monday = match (8 - from_sunday) % 7 {
        0 => 7,
        days => days,
    };
    let monday = today + Duration::days(until_monday);
    let mut times = vec![
        (QuickTime::InAnHour, in_an_hour),
        (
            QuickTime::Tomorrow,
            moment_of(tomorrow.and_time(morning), offset),
        ),
    ];
    if monday != tomorrow {
        times.push((
            QuickTime::NextMonday,
            moment_of(monday.and_time(morning), offset),
        ));
    }
    times
}

/// How far ahead a message may be scheduled, as the deployment's limits say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleBounds {
    pub min_ahead_seconds: u32,
    pub max_ahead_seconds: u32,
}

impl From<&Limits> for ScheduleBounds {
    fn from(limits: &Limits) -> Self {
        ScheduleBounds {
            min_ahead_seconds: limits.scheduled_min_ahead_seconds,
            max_ahead_seconds: limits.scheduled_max_ahead_seconds,
        }
    }
}

/// Why a time cannot be scheduled for, with the bound it is past.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeProblem {
    TooSoon(ScheduleBounds),
    TooFar(ScheduleBounds),
}

impl TimeProblem {
    /// What the time is refused with (`describeTimeProblem`).
    pub fn describe(self) -> String {
        match self {
            TimeProblem::TooSoon(bounds) => {
                tr::scheduled::too_soon(bounds.min_ahead_seconds.div_ceil(60))
            }
            TimeProblem::TooFar(bounds) => {
                tr::scheduled::too_far(bounds.max_ahead_seconds / YEAR_SECONDS)
            }
        }
    }
}

/// Why `at_ms` cannot be scheduled for as of `now_ms`, if it cannot (`timeProblem`); none
/// while the deployment's bounds are not known, which the server then holds it to.
pub fn time_problem(
    at_ms: i64,
    now_ms: i64,
    bounds: Option<ScheduleBounds>,
) -> Option<TimeProblem> {
    let bounds = bounds?;
    let ahead = at_ms - now_ms;
    if ahead < i64::from(bounds.min_ahead_seconds) * 1000 {
        Some(TimeProblem::TooSoon(bounds))
    } else if ahead > i64::from(bounds.max_ahead_seconds) * 1000 {
        Some(TimeProblem::TooFar(bounds))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Spec {
        #[serde(rename = "quickTimes")]
        quick_times: Vec<QuickVector>,
        #[serde(rename = "timeProblem")]
        time_problem: Vec<ProblemVector>,
    }

    #[derive(Deserialize)]
    struct QuickVector {
        name: String,
        now: String,
        times: Vec<(String, String)>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ProblemVector {
        name: String,
        ahead_ms: i64,
        bounds: Option<(u32, u32)>,
        problem: Option<String>,
    }

    fn spec() -> Spec {
        serde_json::from_str(include_str!(
            "../../../../../spec/schedule_time_vectors.json"
        ))
        .expect("the vectors read")
    }

    fn local(text: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S").expect("a local date and time")
    }

    fn key(time: QuickTime) -> &'static str {
        match time {
            QuickTime::InAnHour => "inAnHour",
            QuickTime::Tomorrow => "tomorrow",
            QuickTime::NextMonday => "nextMonday",
        }
    }

    #[test]
    fn quick_times_are_the_vectors_in_every_time_zone() {
        for offset_seconds in [0, 3600 * 9, -3600 * 5 - 1800] {
            let offset = move |_| offset_seconds;
            for vector in spec().quick_times {
                let now = moment_of(local(&vector.now), &offset);
                let times: Vec<(String, String)> = quick_times(now, &offset)
                    .into_iter()
                    .map(|(time, at)| {
                        (
                            key(time).to_owned(),
                            local_date_time(at, &offset)
                                .format("%Y-%m-%dT%H:%M:%S")
                                .to_string(),
                        )
                    })
                    .collect();
                assert_eq!(times, vector.times, "{} at {offset_seconds}", vector.name);
            }
        }
    }

    #[test]
    fn time_problems_are_the_vectors() {
        let now = 1_800_000_000_000;
        for vector in spec().time_problem {
            let bounds = vector.bounds.map(|(min, max)| ScheduleBounds {
                min_ahead_seconds: min,
                max_ahead_seconds: max,
            });
            let found =
                time_problem(now + vector.ahead_ms, now, bounds).map(|problem| match problem {
                    TimeProblem::TooSoon(_) => "tooSoon",
                    TimeProblem::TooFar(_) => "tooFar",
                });
            assert_eq!(found, vector.problem.as_deref(), "{}", vector.name);
        }
    }

    #[test]
    fn a_morning_across_a_change_of_daylight_saving_is_nine_on_the_new_clock() {
        // A zone an hour ahead of UTC until 2026-03-29T01:00Z, and two hours ahead from then.
        let change = 1_774_746_000_000;
        let offset = move |at: i64| if at < change { 3600 } else { 7200 };
        let saturday_noon = moment_of(local("2026-03-28T12:00:00"), &offset);
        let times = quick_times(saturday_noon, &offset);
        let tomorrow = times[1].1;
        assert_eq!(
            local_date_time(tomorrow, &offset),
            local("2026-03-29T09:00:00")
        );
        assert_eq!(tomorrow, 1_774_767_600_000);
    }

    #[test]
    fn the_bounds_are_said_in_minutes_and_whole_years() {
        let bounds = ScheduleBounds {
            min_ahead_seconds: 90,
            max_ahead_seconds: 730 * 86_400,
        };
        assert_eq!(
            TimeProblem::TooSoon(bounds).describe(),
            "Choose a time at least 2 minutes from now."
        );
        assert_eq!(
            TimeProblem::TooFar(bounds).describe(),
            "Choose a time within 2 years of now."
        );
    }
}
