//! A record of what the message list does with its offset, for finding where a view jumps where
//! nothing else can watch, as the TypeScript client's `scrollDiagnostics.ts` keeps one: the
//! conversation tells of every move it makes on purpose (the wheel, the scrollbar, Page Up and
//! Down, a row brought into view by the keyboard), and a watcher samples the first row in view
//! each frame, once the list is laid out and before it is painted, and counts as a jump any
//! frame in which that row moved by other than what was meant. Moves the list makes at layout
//! on purpose are excused rather than measured: following its end (`hold_end`, `scroll_to_end`,
//! an arrival at the latest), holding a linked message centred, and keeping its bottom edge as
//! the view's height changes. Each is noted as it starts and ends.
//!
//! Kept only in a debug build, and there only when `ASPEN_SCROLL_DEBUG=1` is set or a driver
//! turns it on ([`enable`]); the conversation then draws the count over its list, with the
//! entries around the first jump out of sight for a driver to read and a button that copies the
//! whole record. A release build's [`Watch`] holds nothing and draws nothing, and none of the
//! record is compiled into it.

use gpui_kit::*;

/// Keeps the record in every conversation opened from now on, in a debug build; a release build
/// keeps none.
pub fn enable(cx: &mut App) {
    #[cfg(debug_assertions)]
    cx.set_global(kept::On);
    #[cfg(not(debug_assertions))]
    let _ = cx;
}

/// A conversation's hold on its record, which is empty unless the record is kept.
#[derive(Clone, Default)]
pub(crate) struct Watch {
    #[cfg(debug_assertions)]
    kept: Option<std::rc::Rc<std::cell::RefCell<kept::Record>>>,
}

impl Watch {
    pub(crate) fn new(cx: &App) -> Self {
        #[cfg(debug_assertions)]
        {
            let on = cx.has_global::<kept::On>()
                || std::env::var_os("ASPEN_SCROLL_DEBUG").is_some_and(|value| value == "1");
            Self {
                kept: on.then(Default::default),
            }
        }
        #[cfg(not(debug_assertions))]
        {
            let _ = cx;
            Self {}
        }
    }

    /// Does `act`, a move of `list` made on purpose, and takes how far it moved the view as
    /// meant, noting it as `why`'s.
    pub(crate) fn moving(&self, why: &'static str, list: &ListState, act: impl FnOnce()) {
        #[cfg(debug_assertions)]
        if let Some(kept) = &self.kept {
            let before = kept::offset(list);
            act();
            kept.borrow_mut().moved(why, kept::offset(list) - before);
            return;
        }
        let _ = (why, list);
        act();
    }

    /// What goes before the list among its siblings: it brackets each wheel event the list
    /// takes, whose listener a sibling painted before it is called around (capture first,
    /// bubble last), and takes how far the wheel moved the view as meant.
    pub(crate) fn before_list(&self, list: &ListState) -> Option<AnyElement> {
        #[cfg(debug_assertions)]
        if let Some(kept) = &self.kept {
            return Some(kept::wheel(kept.clone(), list.clone()));
        }
        let _ = list;
        None
    }

    /// What goes after the list among its siblings: the watcher, which samples the row at the
    /// top of the view once the list is laid out, `ids` being the list's items, and draws
    /// `view` again when the count or the first jump changes.
    pub(crate) fn after_list<T>(
        &self,
        list: &ListState,
        ids: &[T],
        view: EntityId,
    ) -> Option<AnyElement>
    where
        T: std::fmt::Display,
    {
        #[cfg(debug_assertions)]
        if let Some(kept) = &self.kept {
            let ids = ids.iter().map(kept::short).collect();
            return Some(kept::sampler(kept.clone(), list.clone(), ids, view));
        }
        let _ = (list, ids, view);
        None
    }

    /// The count over the list, the first jump's entries out of sight, and the copy button.
    pub(crate) fn panel(&self, cx: &App) -> Option<AnyElement> {
        #[cfg(debug_assertions)]
        if let Some(kept) = &self.kept {
            return Some(kept::panel(kept.clone(), cx));
        }
        let _ = cx;
        None
    }
}

#[cfg(debug_assertions)]
mod kept {
    use gpui_kit::base::LogicalStyledExt as _;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::component::button::Button;
    use gpui_kit::component::{Sizable as _, h_flex};
    use gpui_kit::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::fmt::Display;
    use std::rc::Rc;
    use std::time::Instant;

    /// How many of the latest entries are kept.
    const KEPT: usize = 400;
    /// How far a row may be off what was meant, in pixels, before a frame counts as a jump.
    const TOLERANCE: f32 = 2.;
    /// How many entries before the first jump, and after it, are kept with it.
    const BEFORE_JUMP: usize = 40;
    const AFTER_JUMP: usize = 10;

    pub(super) struct On;

    impl Global for On {}

    /// How far the list is scrolled down its content, in pixels, as the scrollbar reads it.
    pub(super) fn offset(list: &ListState) -> f32 {
        -f32::from(list.scroll_px_offset_for_scrollbar().y)
    }

    /// The end of an id, enough to tell rows apart in the record.
    pub(super) fn short(id: &impl Display) -> String {
        let id = id.to_string();
        let skip = id.chars().count().saturating_sub(4);
        id.chars().skip(skip).collect()
    }

    /// `value` in whole pixels, with no negative zero.
    fn whole(value: f32) -> f32 {
        value.round() + 0.
    }

    /// What the watcher reads of the first row in view after a layout.
    #[derive(Clone, Debug, PartialEq)]
    pub(super) struct Sample {
        pub id: String,
        pub top: f32,
        pub height: f32,
        pub offset: f32,
    }

    /// What decides whether the list moved the view on purpose at layout.
    #[derive(Clone, Debug, PartialEq)]
    pub(super) struct Frame {
        pub rows: usize,
        pub first: Option<String>,
        pub height: f32,
        /// `Some(false)` while the list scrolls and is not at its end.
        pub at_end: Option<bool>,
        pub centred: Option<usize>,
    }

    pub(super) struct Record {
        entries: VecDeque<String>,
        started: Instant,
        jumps: usize,
        /// How far the view was moved on purpose since the last sample.
        meant: f32,
        /// The entries around the first jump: those before it, and those after.
        first_jump: Option<(Vec<String>, Vec<String>)>,
        last: Option<Sample>,
        frame: Option<Frame>,
        /// Where the list stood as a wheel event began on its way to it.
        wheel_from: Option<f32>,
    }

    impl Default for Record {
        fn default() -> Self {
            Self {
                entries: VecDeque::new(),
                started: Instant::now(),
                jumps: 0,
                meant: 0.,
                first_jump: None,
                last: None,
                frame: None,
                wheel_from: None,
            }
        }
    }

    fn change(what: &str, before: f32, after: f32) -> String {
        format!("{what} {}->{}", whole(before), whole(after))
    }

    impl Record {
        pub(super) fn note(&mut self, what: String) {
            let entry = format!("{:.3} {what}", self.started.elapsed().as_secs_f64());
            if self.entries.len() == KEPT {
                self.entries.pop_front();
            }
            self.entries.push_back(entry.clone());
            if let Some((_, after)) = &mut self.first_jump
                && after.len() < AFTER_JUMP
            {
                after.push(entry);
            }
        }

        /// The view was moved `by` pixels down the content on purpose.
        pub(super) fn moved(&mut self, why: &str, by: f32) {
            if by.abs() >= 0.5 {
                self.note(format!("{why} moved {}", whole(by)));
                self.meant += by;
            }
        }

        /// Takes a layout's sample; whether the count or the first jump changed.
        pub(super) fn sample(&mut self, frame: Frame, seen: Option<Sample>) -> bool {
            let mut excused = None;
            match &self.frame.take() {
                None => excused = Some("first layout"),
                Some(was) => {
                    if was.rows != frame.rows || was.first != frame.first {
                        self.note(format!(
                            "rows {}->{} first {}->{}",
                            was.rows,
                            frame.rows,
                            was.first.as_deref().unwrap_or("-"),
                            frame.first.as_deref().unwrap_or("-")
                        ));
                    }
                    if was.height != frame.height {
                        self.note(change("viewport", was.height, frame.height));
                        excused = Some("viewport");
                    }
                    if was.at_end != frame.at_end {
                        self.note(match frame.at_end {
                            Some(true) => "at the end".to_string(),
                            Some(false) => "left the end".to_string(),
                            None => "not scrolling".to_string(),
                        });
                    }
                    if was.at_end != Some(false) || frame.at_end != Some(false) {
                        excused = excused.or(Some("following the end"));
                    }
                    if was.centred != frame.centred {
                        self.note(match frame.centred {
                            Some(at) => format!("holding row {at} centred"),
                            None => "centred row let go".to_string(),
                        });
                    }
                    if was.centred.is_some() || frame.centred.is_some() {
                        excused = excused.or(Some("centred"));
                    }
                }
            }
            self.frame = Some(frame);
            let meant = std::mem::take(&mut self.meant);
            let mut changed = false;
            if excused.is_none()
                && let (Some(seen), Some(last)) = (&seen, &self.last)
                && seen.id == last.id
            {
                let actual = seen.top - last.top;
                let expected = -meant;
                if (actual - expected).abs() > TOLERANCE {
                    self.jumps += 1;
                    self.note(format!(
                        "JUMP row {} moved {}, meant {}: {} {}",
                        seen.id,
                        whole(actual),
                        whole(expected),
                        change("height", last.height, seen.height),
                        change("offset", last.offset, seen.offset),
                    ));
                    if self.first_jump.is_none() {
                        let before = self.entries.len().saturating_sub(BEFORE_JUMP);
                        self.first_jump = Some((
                            self.entries.iter().skip(before).cloned().collect(),
                            Vec::new(),
                        ));
                    }
                    changed = true;
                }
            }
            self.last = seen;
            changed
        }

        pub(super) fn jumps(&self) -> usize {
            self.jumps
        }

        pub(super) fn first_jump(&self) -> Option<String> {
            self.first_jump
                .as_ref()
                .map(|(before, after)| [before.as_slice(), after.as_slice()].concat().join("\n"))
        }

        pub(super) fn text(&self) -> String {
            self.entries.iter().cloned().collect::<Vec<_>>().join("\n")
        }
    }

    /// An element of no size that brackets each wheel event the list after it takes.
    pub(super) fn wheel(kept: Rc<RefCell<Record>>, list: ListState) -> AnyElement {
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, _| match phase {
                    DispatchPhase::Capture => kept.borrow_mut().wheel_from = Some(offset(&list)),
                    DispatchPhase::Bubble => {
                        let mut kept = kept.borrow_mut();
                        if let Some(from) = kept.wheel_from.take() {
                            kept.moved("wheel", offset(&list) - from);
                        }
                    }
                })
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    /// An element of no size that samples the list before it once it is laid out.
    pub(super) fn sampler(
        kept: Rc<RefCell<Record>>,
        list: ListState,
        ids: Vec<String>,
        view: EntityId,
    ) -> AnyElement {
        canvas(
            move |_, _, cx| {
                let bounds = list.viewport_bounds();
                let rows = ids.len().min(list.item_count());
                let top = list.laid_out_scroll_top().item_ix;
                let seen = (top..rows)
                    .map_while(|at| Some((at, list.bounds_for_item(at)?)))
                    .find(|(_, row)| row.bottom() > bounds.top() && row.top() < bounds.bottom())
                    .map(|(at, row)| Sample {
                        id: ids[at].clone(),
                        top: f32::from(row.top()),
                        height: f32::from(row.size.height),
                        offset: offset(&list),
                    });
                let frame = Frame {
                    rows,
                    first: ids.first().cloned(),
                    height: f32::from(bounds.size.height),
                    at_end: list.is_scrolled_to_end(),
                    centred: list.centred_item(),
                };
                // A wheel event whose bubbling a child stopped (the scrollbar's) never reached
                // the list; the scrollbar told its own move.
                let mut kept = kept.borrow_mut();
                kept.wheel_from = None;
                if kept.sample(frame, seen) {
                    cx.notify(view);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    /// The count over the list, named `scroll-diagnostics` for a driver to read, the entries
    /// around the first jump out of sight for the same driver, and a button copying the whole
    /// record for a report. Not localized: a developer's tool, never in a build people use.
    pub(super) fn panel(kept: Rc<RefCell<Record>>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let record = kept.borrow();
        let count = format!("scroll-diagnostics jumps {}", record.jumps());
        h_flex()
            .absolute()
            .top_2()
            .inset_e(px(16.), cx)
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_xs()
            .child(
                div()
                    .id("scroll-diagnostics")
                    .aria_label(count.clone())
                    .child(count)
                    .test_support(),
            )
            .children(record.first_jump().map(|log| {
                div()
                    .id("scroll-jump-log")
                    .aria_label(format!("scroll-jump-log {log}"))
                    .size_0()
                    .overflow_hidden()
                    .test_support()
            }))
            .child(
                Button::new("scroll-diagnostics-copy")
                    .label("Copy log")
                    .xsmall()
                    .outline()
                    .on_click({
                        let kept = kept.clone();
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(kept.borrow().text()))
                        }
                    }),
            )
            .into_any_element()
    }

    #[cfg(test)]
    mod tests {
        // Named one by one: the module's glob of `gpui_kit` brings GPUI's own `test` attribute.
        use super::{AFTER_JUMP, BEFORE_JUMP, Frame, KEPT, Record, Sample, short};

        fn frame(at_end: Option<bool>) -> Frame {
            Frame {
                rows: 10,
                first: Some("0001".to_string()),
                height: 600.,
                at_end,
                centred: None,
            }
        }

        fn row(id: &str, top: f32) -> Option<Sample> {
            Some(Sample {
                id: id.to_string(),
                top,
                height: 40.,
                offset: 0.,
            })
        }

        /// A record past its first layout, scrolled back from the end, with `id` at `top`.
        fn scrolled(id: &str, top: f32) -> Record {
            let mut record = Record::default();
            record.sample(frame(Some(false)), row(id, top));
            record.sample(frame(Some(false)), row(id, top));
            assert_eq!(record.jumps(), 0);
            record
        }

        #[test]
        fn a_row_moving_by_what_was_meant_is_no_jump() {
            let mut record = scrolled("aaaa", 100.);
            record.moved("wheel", 30.);
            assert!(!record.sample(frame(Some(false)), row("aaaa", 70.)));
            record.moved("wheel", -31.);
            assert!(!record.sample(frame(Some(false)), row("aaaa", 101.)));
            assert_eq!(record.jumps(), 0);
            assert!(record.text().contains("wheel moved 30"));
        }

        #[test]
        fn a_row_moving_by_more_than_the_tolerance_unmeant_is_a_jump() {
            let mut record = scrolled("aaaa", 100.);
            assert!(!record.sample(frame(Some(false)), row("aaaa", 102.)));
            assert!(record.sample(frame(Some(false)), row("aaaa", 140.)));
            assert_eq!(record.jumps(), 1);
            let log = record.first_jump().expect("the first jump is kept");
            assert!(log.contains("JUMP row aaaa moved 38, meant 0"), "{log}");
            // A wheel's move unmatched by the row is one too.
            record.moved("wheel", 50.);
            assert!(record.sample(frame(Some(false)), row("aaaa", 140.)));
            assert_eq!(record.jumps(), 2);
        }

        #[test]
        fn another_row_at_the_top_is_not_compared() {
            let mut record = scrolled("aaaa", 100.);
            assert!(!record.sample(frame(Some(false)), row("bbbb", 400.)));
            assert!(!record.sample(frame(Some(false)), None));
            assert_eq!(record.jumps(), 0);
        }

        #[test]
        fn the_lists_own_moves_at_layout_are_excused_and_noted() {
            let mut record = scrolled("aaaa", 100.);
            // Following the end: arriving there, and while there.
            assert!(!record.sample(frame(Some(true)), row("aaaa", 20.)));
            assert!(!record.sample(frame(Some(true)), row("aaaa", -40.)));
            // Leaving it, the frame after is still excused.
            assert!(!record.sample(frame(Some(false)), row("aaaa", 0.)));
            assert!(!record.sample(frame(Some(false)), row("aaaa", 0.)));
            // A list too short to scroll.
            assert!(!record.sample(frame(None), row("aaaa", 300.)));
            assert!(!record.sample(frame(Some(false)), row("aaaa", 0.)));
            assert!(!record.sample(frame(Some(false)), row("aaaa", 0.)));
            // A centred row, held and let go.
            let centred = Frame {
                centred: Some(4),
                ..frame(Some(false))
            };
            assert!(!record.sample(centred.clone(), row("aaaa", 250.)));
            assert!(!record.sample(centred, row("aaaa", 200.)));
            assert!(!record.sample(frame(Some(false)), row("aaaa", 0.)));
            assert!(!record.sample(frame(Some(false)), row("aaaa", 0.)));
            // The viewport's height changing.
            let shorter = Frame {
                height: 500.,
                ..frame(Some(false))
            };
            assert!(!record.sample(shorter.clone(), row("aaaa", -100.)));
            assert!(!record.sample(shorter, row("aaaa", -100.)));
            assert_eq!(record.jumps(), 0);
            let text = record.text();
            for noted in [
                "at the end",
                "left the end",
                "not scrolling",
                "holding row 4 centred",
                "centred row let go",
                "viewport 600->500",
            ] {
                assert!(text.contains(noted), "{noted} in {text}");
            }
        }

        #[test]
        fn the_window_changing_is_noted() {
            let mut record = scrolled("aaaa", 100.);
            let more = Frame {
                rows: 60,
                first: Some("0099".to_string()),
                ..frame(Some(false))
            };
            assert!(!record.sample(more, row("aaaa", 100.)));
            assert!(record.text().contains("rows 10->60 first 0001->0099"));
        }

        #[test]
        fn the_record_keeps_the_latest_and_the_first_jumps_surroundings() {
            let mut record = scrolled("aaaa", 100.);
            for at in 0..100 {
                record.note(format!("before {at}"));
            }
            assert!(record.sample(frame(Some(false)), row("aaaa", 200.)));
            for at in 0..20 {
                record.note(format!("after {at}"));
            }
            assert!(record.sample(frame(Some(false)), row("aaaa", 300.)));
            let first = record.first_jump().unwrap();
            let lines: Vec<&str> = first.lines().collect();
            assert_eq!(lines.len(), BEFORE_JUMP + AFTER_JUMP);
            assert!(lines[0].ends_with("before 61"), "{}", lines[0]);
            assert!(lines[BEFORE_JUMP - 1].contains("JUMP"));
            assert!(lines.last().unwrap().ends_with("after 9"));
            for at in 0..KEPT {
                record.note(format!("filler {at}"));
            }
            assert_eq!(record.text().lines().count(), KEPT);
            assert_eq!(record.jumps(), 2);
        }

        #[test]
        fn an_id_is_told_by_its_end() {
            assert_eq!(short(&"0190a5c2-0000-7000-8000-00000000beef"), "beef");
            assert_eq!(short(&"ab"), "ab");
        }
    }
}
