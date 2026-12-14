//! A date and time typed segment by segment in the app's language (React Aria's `DateField` at
//! minute granularity): the year, month, day, hour, and minute, and the half of the day where
//! the language reads a twelve-hour clock, in the order and with the punctuation the language
//! writes them (`i18n::date_field_layout`).
//!
//! The field is one stop for Tab. Inside it one segment is chosen at a time: Left and Right move
//! between them as they are drawn, digits type into the chosen one and move on once no further
//! digit could fit, Up and Down step it (wrapping within it; an empty one starts from the time
//! the field was opened at), Backspace and Delete empty it, and the first letter of a half of
//! the day chooses it. A press on a segment chooses it. Its value is a date and time on the
//! reader's clock once every segment holds one; a day past its month's end reads as that
//! month's last.

use aspen_client_core::i18n::{self, DateFieldLayout, DateFieldPiece, Direction};
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// What the field tells whoever holds it.
pub enum DateFieldEvent {
    Change,
}

/// A segment that holds a number or a half of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Segment {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    DayPeriod,
}

impl Segment {
    fn of(piece: &DateFieldPiece) -> Option<Segment> {
        match piece {
            DateFieldPiece::Year => Some(Segment::Year),
            DateFieldPiece::Month => Some(Segment::Month),
            DateFieldPiece::Day => Some(Segment::Day),
            DateFieldPiece::Hour => Some(Segment::Hour),
            DateFieldPiece::Minute => Some(Segment::Minute),
            DateFieldPiece::DayPeriod => Some(Segment::DayPeriod),
            DateFieldPiece::Literal(_) => None,
        }
    }
}

/// What the segments hold, and which is chosen.
#[derive(Clone)]
struct Segments {
    layout: DateFieldLayout,
    /// What each segment holds, by `Segment`'s order; the hour as the field shows it (1 to 12
    /// on a twelve-hour clock), and the half of the day as 0 for the morning's and 1 for the
    /// afternoon's.
    values: [Option<u32>; 6],
    /// Where Up and Down start an empty segment from.
    opened: NaiveDateTime,
    chosen: Segment,
    /// The digits typed into the chosen segment so far.
    typed: String,
}

impl Segments {
    fn new(layout: DateFieldLayout, initial: Option<NaiveDateTime>, opened: NaiveDateTime) -> Self {
        let chosen = layout
            .pieces
            .iter()
            .find_map(Segment::of)
            .unwrap_or(Segment::Year);
        let mut segments = Segments {
            layout,
            values: [None; 6],
            opened,
            chosen,
            typed: String::new(),
        };
        if let Some(initial) = initial {
            segments.values = segments.holding(initial);
        }
        segments
    }

    fn twelve_hours(&self) -> bool {
        self.layout.day_periods.is_some()
    }

    /// What each segment holds for `at`.
    fn holding(&self, at: NaiveDateTime) -> [Option<u32>; 6] {
        let hour = at.hour();
        [
            Some(at.year().max(1) as u32),
            Some(at.month()),
            Some(at.day()),
            Some(if self.twelve_hours() {
                match hour % 12 {
                    0 => 12,
                    hour => hour,
                }
            } else {
                hour
            }),
            Some(at.minute()),
            Some(u32::from(hour >= 12)),
        ]
    }

    /// The date and time held, once every segment shown holds a value.
    fn value(&self) -> Option<NaiveDateTime> {
        let [year, month, day, hour, minute, period] = self.values;
        let (year, month, day, minute) = (year?, month?, day?, minute?);
        let hour = match (self.twelve_hours(), hour?) {
            (false, hour) => hour,
            (true, hour) => hour % 12 + 12 * period?,
        };
        let year = i32::try_from(year).ok()?;
        let last_day = (28..=31)
            .rev()
            .find(|day| NaiveDate::from_ymd_opt(year, month, *day).is_some())?;
        let date = NaiveDate::from_ymd_opt(year, month, day.min(last_day))?;
        Some(date.and_time(NaiveTime::from_hms_opt(hour, minute, 0)?))
    }

    fn range(&self, segment: Segment) -> (u32, u32) {
        match segment {
            Segment::Year => (1, 9999),
            Segment::Month => (1, 12),
            Segment::Day => (1, 31),
            Segment::Hour if self.twelve_hours() => (1, 12),
            Segment::Hour => (0, 23),
            Segment::Minute => (0, 59),
            Segment::DayPeriod => (0, 1),
        }
    }

    fn shown_segments(&self) -> Vec<Segment> {
        self.layout.pieces.iter().filter_map(Segment::of).collect()
    }

    /// Chooses the segment `step` places along from the chosen one, as they are drawn.
    fn move_by(&mut self, step: isize) {
        let segments = self.shown_segments();
        let Some(at) = segments.iter().position(|segment| *segment == self.chosen) else {
            return;
        };
        let next = (at as isize + step).clamp(0, segments.len() as isize - 1) as usize;
        self.chosen = segments[next];
        self.typed.clear();
    }

    fn step(&mut self, step: i64) {
        self.typed.clear();
        let segment = self.chosen;
        let (min, max) = self.range(segment);
        let next = match self.values[segment as usize] {
            None => self.holding(self.opened)[segment as usize].unwrap_or(min),
            Some(value) => {
                let span = i64::from(max - min + 1);
                let stepped = (i64::from(value - min) + step).rem_euclid(span);
                min + stepped as u32
            }
        };
        self.values[segment as usize] = Some(next);
    }

    /// Types `digit` into the chosen segment, moving on once no further digit could fit;
    /// whether it was taken.
    fn type_digit(&mut self, digit: char) -> bool {
        let segment = self.chosen;
        let Some(value) = digit.to_digit(10) else {
            return false;
        };
        if segment == Segment::DayPeriod {
            return false;
        }
        let (min, max) = self.range(segment);
        self.typed.push(digit);
        let mut typed: u32 = self.typed.parse().unwrap_or(0);
        if typed > max {
            self.typed = digit.to_string();
            typed = value;
        }
        let full = typed * 10 > max || self.typed.len() >= max.to_string().len();
        self.values[segment as usize] = Some(if full { typed.max(min) } else { typed });
        if full {
            self.move_by(1);
        }
        true
    }

    /// Chooses the half of the day whose name begins with `letter`; whether one did.
    fn type_letter(&mut self, letter: char) -> bool {
        let Some(periods) = &self.layout.day_periods else {
            return false;
        };
        if self.chosen != Segment::DayPeriod {
            return false;
        }
        let Some(at) = periods.iter().position(|period| {
            period
                .chars()
                .next()
                .is_some_and(|start| start.to_lowercase().eq(letter.to_lowercase()))
        }) else {
            return false;
        };
        self.values[Segment::DayPeriod as usize] = Some(at as u32);
        true
    }

    fn clear(&mut self) {
        self.typed.clear();
        self.values[self.chosen as usize] = None;
    }

    /// What a segment shows: its value, padded as the language pads it, or a placeholder.
    fn shown(&self, segment: Segment) -> String {
        let value = self.values[segment as usize];
        match (segment, value) {
            (Segment::DayPeriod, Some(at)) => self
                .layout
                .day_periods
                .as_ref()
                .map(|periods| periods[at as usize].clone())
                .unwrap_or_default(),
            (Segment::Year, Some(year)) => format!("{year:04}"),
            (Segment::Minute, Some(value)) => format!("{value:02}"),
            (Segment::Month | Segment::Day | Segment::Hour, Some(value)) => value.to_string(),
            (Segment::Year, None) => "––––".to_owned(),
            (
                Segment::Month
                | Segment::Day
                | Segment::Hour
                | Segment::Minute
                | Segment::DayPeriod,
                None,
            ) => "––".to_owned(),
        }
    }
}

pub struct DateField {
    focus: FocusHandle,
    segments: Segments,
    label: SharedString,
    invalid: bool,
}

impl EventEmitter<DateFieldEvent> for DateField {}

impl DateField {
    /// A field named `label` for assistive technology, holding `initial` if given, whose empty
    /// segments step from `opened`.
    pub fn new(
        label: impl Into<SharedString>,
        initial: Option<NaiveDateTime>,
        opened: NaiveDateTime,
        cx: &mut Context<Self>,
    ) -> Self {
        DateField {
            focus: cx.focus_handle(),
            segments: Segments::new(i18n::date_field_layout(), initial, opened),
            label: label.into(),
            invalid: false,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// Marks the field as holding a time that cannot be used, which the form says why.
    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        if self.invalid != invalid {
            self.invalid = invalid;
            cx.notify();
        }
    }

    /// The date and time held, on the reader's clock, once every segment holds a value.
    pub fn value(&self) -> Option<NaiveDateTime> {
        self.segments.value()
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.control || keystroke.modifiers.platform || keystroke.modifiers.alt {
            return;
        }
        let forward = match i18n::shown().direction {
            Direction::LeftToRight => 1,
            Direction::RightToLeft => -1,
        };
        let before = self.segments.values;
        let segments = &mut self.segments;
        let taken = match keystroke.key.as_str() {
            "left" => {
                segments.move_by(-forward);
                true
            }
            "right" => {
                segments.move_by(forward);
                true
            }
            "up" => {
                segments.step(1);
                true
            }
            "down" => {
                segments.step(-1);
                true
            }
            "backspace" | "delete" => {
                segments.clear();
                true
            }
            key => {
                let typed = keystroke.key_char.as_deref().unwrap_or(key);
                let mut chars = typed.chars();
                match (chars.next(), chars.next()) {
                    (Some(first), None) => {
                        segments.type_digit(first) || segments.type_letter(first)
                    }
                    _ => false,
                }
            }
        };
        if !taken {
            return;
        }
        if self.segments.values != before {
            cx.emit(DateFieldEvent::Change);
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}

impl Focusable for DateField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DateField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let theme = cx.theme();
        let segments = &self.segments;
        let pieces = segments
            .layout
            .pieces
            .iter()
            .enumerate()
            .map(|(at, piece)| {
                let Some(segment) = Segment::of(piece) else {
                    let DateFieldPiece::Literal(text) = piece else {
                        return div().into_any_element();
                    };
                    return div()
                        .text_color(theme.muted_foreground)
                        .child(text.clone())
                        .into_any_element();
                };
                let chosen = focused && segment == segments.chosen;
                let value = segments.values[segment as usize];
                let (min, max) = segments.range(segment);
                let shown = segments.shown(segment);
                div()
                    .id(("date-segment", at))
                    .role(Role::SpinButton)
                    .aria_label(self.label.clone())
                    .when_some(value, |segment, value| {
                        segment.aria_numeric_value(f64::from(value))
                    })
                    .aria_min_numeric_value(f64::from(min))
                    .aria_max_numeric_value(f64::from(max))
                    .aria_value(shown.clone())
                    .when(chosen, |segment| segment.aria_active_descendant())
                    .px_0p5()
                    .rounded_sm()
                    .when(value.is_none(), |segment| {
                        segment.text_color(theme.muted_foreground)
                    })
                    .when(chosen, |segment| {
                        segment
                            .bg(theme.primary)
                            .text_color(theme.primary_foreground)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |field, _, window, cx| {
                            field.segments.chosen = segment;
                            field.segments.typed.clear();
                            window.focus(&field.focus, cx);
                            cx.notify();
                        }),
                    )
                    .child(shown)
                    .test_support()
                    .into_any_element()
            });
        div()
            .id("date-field")
            .role(Role::Group)
            .aria_label(self.label.clone())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_wrap()
            .items_center()
            .px_3()
            .py_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(if self.invalid {
                theme.danger
            } else if focused {
                theme.ring
            } else {
                theme.input
            })
            .bg(theme.background)
            .text_sm()
            .children(pieces)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::{DateFieldLayout, DateFieldPiece, Segment, Segments};
    use chrono::{NaiveDate, NaiveDateTime};

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .and_then(|date| date.and_hms_opt(hour, minute, 0))
            .expect("a time")
    }

    /// en-US's layout: month/day/year, hour:minute and the half of the day.
    fn twelve_hours() -> DateFieldLayout {
        use DateFieldPiece::*;
        DateFieldLayout {
            pieces: vec![
                Month,
                Literal("/".into()),
                Day,
                Literal("/".into()),
                Year,
                Literal(", ".into()),
                Hour,
                Literal(":".into()),
                Minute,
                Literal("\u{202f}".into()),
                DayPeriod,
            ],
            day_periods: Some(["AM".into(), "PM".into()]),
        }
    }

    /// es's layout: day/month/year, hour:minute on a twenty-four-hour clock.
    fn twenty_four_hours() -> DateFieldLayout {
        use DateFieldPiece::*;
        DateFieldLayout {
            pieces: vec![
                Day,
                Literal("/".into()),
                Month,
                Literal("/".into()),
                Year,
                Literal(", ".into()),
                Hour,
                Literal(":".into()),
                Minute,
            ],
            day_periods: None,
        }
    }

    fn typed(segments: &mut Segments, text: &str) {
        for typed in text.chars() {
            assert!(
                segments.type_digit(typed) || segments.type_letter(typed),
                "{typed} is taken"
            );
        }
    }

    #[test]
    fn typing_each_segment_in_turn_makes_a_time_in_the_order_the_language_writes() {
        let opened = at(2026, 11, 25, 13, 38);
        let mut segments = Segments::new(twelve_hours(), None, opened);
        typed(&mut segments, "12142026");
        assert_eq!(
            segments.value(),
            None,
            "no time until every segment is held"
        );
        typed(&mut segments, "0605p");
        assert_eq!(segments.value(), Some(at(2026, 12, 14, 18, 5)));

        let mut segments = Segments::new(twenty_four_hours(), None, opened);
        typed(&mut segments, "1412202618");
        assert_eq!(segments.value(), None);
        typed(&mut segments, "05");
        assert_eq!(segments.value(), Some(at(2026, 12, 14, 18, 5)));
    }

    #[test]
    fn a_digit_that_could_not_be_followed_moves_on_at_once() {
        let mut segments = Segments::new(twelve_hours(), None, at(2026, 11, 25, 13, 38));
        typed(&mut segments, "4");
        assert_eq!(
            segments.chosen,
            Segment::Day,
            "no month begins 4 and goes on"
        );
        typed(&mut segments, "1");
        assert_eq!(segments.chosen, Segment::Day, "a day may begin 1 and go on");
        typed(&mut segments, "9");
        assert_eq!(segments.values[Segment::Day as usize], Some(19));
        assert_eq!(segments.chosen, Segment::Year);
    }

    #[test]
    fn noon_and_midnight_read_as_twelve() {
        let layout = twelve_hours();
        let segments = Segments::new(
            layout.clone(),
            Some(at(2026, 1, 1, 0, 0)),
            at(2026, 1, 1, 0, 0),
        );
        assert_eq!(segments.shown(Segment::Hour), "12");
        assert_eq!(segments.shown(Segment::DayPeriod), "AM");
        assert_eq!(segments.value(), Some(at(2026, 1, 1, 0, 0)));
        let segments = Segments::new(layout, Some(at(2026, 1, 1, 12, 30)), at(2026, 1, 1, 0, 0));
        assert_eq!(segments.shown(Segment::Hour), "12");
        assert_eq!(segments.shown(Segment::DayPeriod), "PM");
        assert_eq!(segments.value(), Some(at(2026, 1, 1, 12, 30)));
    }

    #[test]
    fn stepping_wraps_within_a_segment_and_starts_an_empty_one_from_the_opening() {
        let opened = at(2026, 11, 25, 13, 38);
        let mut segments = Segments::new(twenty_four_hours(), None, opened);
        segments.step(1);
        assert_eq!(segments.values[Segment::Day as usize], Some(25));
        segments.step(-1);
        assert_eq!(segments.values[Segment::Day as usize], Some(24));
        segments.chosen = Segment::Minute;
        segments.step(-1);
        assert_eq!(segments.values[Segment::Minute as usize], Some(38));
        segments.values[Segment::Minute as usize] = Some(0);
        segments.step(-1);
        assert_eq!(segments.values[Segment::Minute as usize], Some(59));
    }

    #[test]
    fn a_day_past_its_month_reads_as_the_last_and_an_emptied_segment_takes_the_value_away() {
        let mut segments = Segments::new(
            twenty_four_hours(),
            Some(at(2027, 2, 1, 9, 0)),
            at(2026, 1, 1, 0, 0),
        );
        segments.values[Segment::Day as usize] = Some(31);
        assert_eq!(segments.value(), Some(at(2027, 2, 28, 9, 0)));
        segments.chosen = Segment::Hour;
        segments.clear();
        assert_eq!(segments.value(), None);
        assert_eq!(segments.shown(Segment::Hour), "––");
    }

    #[test]
    fn left_and_right_stop_at_the_ends() {
        let mut segments = Segments::new(twenty_four_hours(), None, at(2026, 1, 1, 0, 0));
        segments.move_by(-1);
        assert_eq!(segments.chosen, Segment::Day);
        for _ in 0..10 {
            segments.move_by(1);
        }
        assert_eq!(segments.chosen, Segment::Minute);
    }
}
