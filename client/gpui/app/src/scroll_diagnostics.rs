//! A record of what the message list does with its offset, for finding where a view jumps where
//! nothing else can watch, as the TypeScript client's `scrollDiagnostics.ts` keeps one: the
//! conversation tells of every move it makes on purpose (the wheel, the scrollbar, Page Up and
//! Down, a row brought into view by the keyboard), and a watcher samples the first row in view
//! each frame, once the list is laid out and before it is painted, and counts as a jump any
//! frame in which that row moved by other than what was meant. The moves the list makes at
//! layout on purpose are measured against what each is for, as the TypeScript client's list
//! tells the record of the moves it makes itself: pinned to its end, the newest row in view
//! keeps its place over the view's bottom; holding a linked message centred, that row keeps its
//! place in the view (its middle at the view's, or its top at the top where it is taller than
//! the view or the list cannot scroll so far); and keeping its bottom edge as the view loses
//! height, the list tells how far it moved, which is taken as meant, as is a move the
//! conversation asks of the next layout (to the latest, wherever the end then is). Only the frame
//! in which a row is first centred is not measured, as nothing tells where that row was meant to
//! land before the list lays it out. Each is noted as it starts and ends.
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

    /// Does `act`, which asks `list` to move at its next layout to wherever that is (its end),
    /// and takes how far that layout moves the view as meant, noting it as `why`'s.
    pub(crate) fn moving_at_layout(&self, why: &'static str, act: impl FnOnce()) {
        #[cfg(debug_assertions)]
        if let Some(kept) = &self.kept {
            kept.borrow_mut().moving_at_layout(why);
        }
        let _ = why;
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

    /// Where a row was drawn after a layout, in the window.
    #[derive(Clone, Debug, PartialEq)]
    pub(super) struct Row {
        pub id: String,
        pub top: f32,
        pub height: f32,
    }

    impl Row {
        fn bottom(&self) -> f32 {
            self.top + self.height
        }
    }

    /// What the watcher reads of the view after a layout.
    #[derive(Clone, Debug, PartialEq)]
    pub(super) struct Sample {
        /// The first row in view and the last.
        pub first: Row,
        pub last: Row,
        /// The row held centred, where one is and it is drawn.
        pub centred: Option<Row>,
        /// The view's top and bottom, in the window.
        pub top: f32,
        pub bottom: f32,
        pub offset: f32,
    }

    /// What decides how the list was meant to place the view at layout.
    #[derive(Clone, Debug, PartialEq)]
    pub(super) struct Frame {
        pub rows: usize,
        pub first: Option<String>,
        pub height: f32,
        /// Whether the list is pinned to its end, each layout putting its last row at the bottom.
        pub pinned: bool,
        pub centred: Option<usize>,
    }

    /// How the list holds the view, which says what a layout is meant to keep still.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Hold {
        /// By its end: the newest row keeps its place over the view's bottom.
        Pinned,
        /// By a row it centres.
        Centred(usize),
        /// By the row at the top of the view, which moves only as the view is moved.
        Anchored,
    }

    impl Frame {
        fn hold(&self) -> Hold {
            match (self.centred, self.pinned) {
                (Some(at), _) => Hold::Centred(at),
                (None, true) => Hold::Pinned,
                (None, false) => Hold::Anchored,
            }
        }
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
        /// Why the list was asked to move at its next layout, which then moves it as asked.
        at_layout: Option<&'static str>,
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
                at_layout: None,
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

        /// The list was asked, for `why`, to move at its next layout, where it goes wherever
        /// that is (`ListState::scroll_to_end`), and its move then is taken as meant.
        pub(super) fn moving_at_layout(&mut self, why: &'static str) {
            self.at_layout = Some(why);
        }

        /// Takes a layout's sample; whether the count or the first jump changed.
        pub(super) fn sample(&mut self, frame: Frame, seen: Option<Sample>) -> bool {
            let was = self.frame.take();
            if let Some(was) = &was {
                self.note_changes(was, &frame);
            }
            let hold = (was.as_ref().map(Frame::hold), frame.hold());
            self.frame = Some(frame);
            let last = std::mem::replace(&mut self.last, seen.clone());
            let at_layout = self.at_layout.take();
            let (Some(seen), Some(last)) = (seen, last) else {
                self.meant = 0.;
                return false;
            };
            if let Some(why) = at_layout {
                self.moved(why, seen.offset - last.offset);
            }
            let meant = std::mem::take(&mut self.meant);
            // The row the hold keeps still, how far it moved in the window, and how far that is
            // off what was meant; `None` where no row is to be compared.
            let measured = match hold {
                // The first layout, and a row first centred: nothing says where it was meant to
                // land.
                (None, _) => None,
                (Some(was), Hold::Centred(now)) if was != Hold::Centred(now) => None,
                (Some(_), Hold::Centred(_)) => match (&last.centred, &seen.centred) {
                    (Some(before), Some(after)) if before.id == after.id => {
                        // Kept in the view's middle, at its top, or (the list ending) at its
                        // bottom: whichever the row keeps is the one it is held by.
                        let middle = |sample: &Sample, row: &Row| {
                            row.top + row.height / 2. - (sample.top + sample.bottom) / 2.
                        };
                        let off = [
                            middle(&seen, after) - middle(&last, before),
                            (after.top - seen.top) - (before.top - last.top),
                            (after.bottom() - seen.bottom) - (before.bottom() - last.bottom),
                        ]
                        .into_iter()
                        .map(|moved| moved + meant)
                        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
                        .unwrap_or_default();
                        Some((after.id.clone(), after.top - before.top, off))
                    }
                    _ => None,
                },
                (Some(Hold::Pinned), Hold::Pinned) => (seen.last.id == last.last.id).then(|| {
                    let below = |sample: &Sample| sample.bottom - sample.last.bottom();
                    (
                        seen.last.id.clone(),
                        seen.last.top - last.last.top,
                        below(&last) - below(&seen) + meant,
                    )
                }),
                (Some(_), Hold::Pinned | Hold::Anchored) => {
                    (seen.first.id == last.first.id).then(|| {
                        let moved = (seen.first.top - seen.top) - (last.first.top - last.top);
                        (seen.first.id.clone(), moved, moved + meant)
                    })
                }
            };
            let Some((id, moved, off)) = measured else {
                return false;
            };
            if off.abs() <= TOLERANCE {
                return false;
            }
            self.jumps += 1;
            self.note(format!(
                "JUMP row {id} moved {}, meant {}, held {:?}: {} {}",
                whole(moved),
                whole(moved - off),
                hold.1,
                change("height", last.first.height, seen.first.height),
                change("offset", last.offset, seen.offset),
            ));
            if self.first_jump.is_none() {
                let before = self.entries.len().saturating_sub(BEFORE_JUMP);
                self.first_jump = Some((
                    self.entries.iter().skip(before).cloned().collect(),
                    Vec::new(),
                ));
            }
            true
        }

        /// Notes what changed between two layouts' frames.
        fn note_changes(&mut self, was: &Frame, frame: &Frame) {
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
            }
            if was.pinned != frame.pinned {
                self.note(
                    if frame.pinned {
                        "pinned to the end"
                    } else {
                        "let go of the end"
                    }
                    .to_string(),
                );
            }
            if was.centred != frame.centred {
                self.note(match frame.centred {
                    Some(at) => format!("holding row {at} centred"),
                    None => "centred row let go".to_string(),
                });
            }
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
                let row = |at: usize| {
                    let drawn = list.bounds_for_item(at)?;
                    Some(Row {
                        id: ids.get(at)?.clone(),
                        top: f32::from(drawn.top()),
                        height: f32::from(drawn.size.height),
                    })
                };
                let in_view = |row: &Row| {
                    row.bottom() > f32::from(bounds.top()) && row.top < f32::from(bounds.bottom())
                };
                let top = list.laid_out_scroll_top().item_ix;
                let mut shown = (top..rows).map_while(row).skip_while(|row| !in_view(row));
                let seen = shown.next().map(|first| {
                    let last = shown
                        .take_while(in_view)
                        .last()
                        .unwrap_or_else(|| first.clone());
                    Sample {
                        first,
                        last,
                        centred: list.centred_item().and_then(row),
                        top: f32::from(bounds.top()),
                        bottom: f32::from(bounds.bottom()),
                        offset: offset(&list),
                    }
                });
                let frame = Frame {
                    rows,
                    first: ids.first().cloned(),
                    height: f32::from(bounds.size.height),
                    pinned: list.is_pinned_to_end(),
                    centred: list.centred_item(),
                };
                // A wheel event whose bubbling a child stopped (the scrollbar's) never reached
                // the list; the scrollbar told its own move.
                let mut kept = kept.borrow_mut();
                kept.wheel_from = None;
                kept.moved("bottom edge kept", f32::from(list.take_bottom_edge_kept()));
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
        use super::{AFTER_JUMP, BEFORE_JUMP, Frame, KEPT, Record, Row, Sample, short};

        const ROW: f32 = 40.;

        fn frame(pinned: bool) -> Frame {
            Frame {
                rows: 10,
                first: Some("0001".to_string()),
                height: 600.,
                pinned,
                centred: None,
            }
        }

        fn centring(at: usize) -> Frame {
            Frame {
                centred: Some(at),
                ..frame(false)
            }
        }

        fn row(id: &str, top: f32) -> Row {
            Row {
                id: id.to_string(),
                top,
                height: ROW,
            }
        }

        /// A view from 0 to `bottom` showing `first` at `top` and, `ROW` apart, the rows after it
        /// down to `last`.
        fn view(first: &str, top: f32, last: &str, bottom: f32) -> Option<Sample> {
            let rows = ((bottom - top) / ROW).ceil().max(1.) - 1.;
            Some(Sample {
                first: row(first, top),
                last: row(last, top + rows * ROW),
                centred: None,
                top: 0.,
                bottom,
                offset: 0.,
            })
        }

        fn at(id: &str, top: f32) -> Option<Sample> {
            view(id, top, "zzzz", 600.)
        }

        /// `sample` with `centred` held at `top`.
        fn holding(sample: Option<Sample>, centred: Row) -> Option<Sample> {
            sample.map(|sample| Sample {
                centred: Some(centred),
                ..sample
            })
        }

        /// A record past its first layout, scrolled back from the end, with `id` at `top`.
        fn scrolled(id: &str, top: f32) -> Record {
            let mut record = Record::default();
            record.sample(frame(false), at(id, top));
            record.sample(frame(false), at(id, top));
            assert_eq!(record.jumps(), 0);
            record
        }

        #[test]
        fn a_row_moving_by_what_was_meant_is_no_jump() {
            let mut record = scrolled("aaaa", 100.);
            record.moved("wheel", 30.);
            assert!(!record.sample(frame(false), at("aaaa", 70.)));
            record.moved("wheel", -31.);
            assert!(!record.sample(frame(false), at("aaaa", 101.)));
            assert_eq!(record.jumps(), 0);
            assert!(record.text().contains("wheel moved 30"));
        }

        #[test]
        fn a_row_moving_by_more_than_the_tolerance_unmeant_is_a_jump() {
            let mut record = scrolled("aaaa", 100.);
            assert!(!record.sample(frame(false), at("aaaa", 102.)));
            assert!(record.sample(frame(false), at("aaaa", 140.)));
            assert_eq!(record.jumps(), 1);
            let log = record.first_jump().expect("the first jump is kept");
            assert!(log.contains("JUMP row aaaa moved 38, meant 0"), "{log}");
            // A wheel's move unmatched by the row is one too.
            record.moved("wheel", 50.);
            assert!(record.sample(frame(false), at("aaaa", 140.)));
            assert_eq!(record.jumps(), 2);
        }

        #[test]
        fn another_row_at_the_top_is_not_compared() {
            let mut record = scrolled("aaaa", 100.);
            assert!(!record.sample(frame(false), at("bbbb", 400.)));
            assert!(!record.sample(frame(false), None));
            assert!(!record.sample(frame(false), at("bbbb", 0.)));
            assert_eq!(record.jumps(), 0);
        }

        #[test]
        fn pinned_to_the_end_the_newest_row_keeps_its_place_over_the_bottom() {
            let mut record = Record::default();
            record.sample(frame(true), view("aaaa", -20., "zzzz", 600.));
            // The view losing height from below: every row rises with its bottom.
            assert!(!record.sample(frame(true), view("aaaa", -120., "zzzz", 500.)));
            // A newer row arriving is not compared.
            assert!(!record.sample(frame(true), view("aaaa", -160., "yyyy", 500.)));
            assert_eq!(record.jumps(), 0);
            // The newest row moving off the bottom while pinned is a jump, whatever the first
            // row does.
            assert!(record.sample(frame(true), view("aaaa", -100., "yyyy", 500.)));
            assert_eq!(record.jumps(), 1);
            // Let go by the wheel, the first row is compared again.
            record.moved("wheel", -40.);
            assert!(!record.sample(frame(false), view("aaaa", -60., "yyyy", 500.)));
            assert_eq!(record.jumps(), 1);
        }

        #[test]
        fn a_move_asked_of_the_next_layout_is_meant_wherever_it_lands() {
            let mut record = scrolled("aaaa", 100.);
            record.moving_at_layout("latest");
            let end = view("aaaa", -900., "zzzz", 600.).map(|sample| Sample {
                offset: 1000.,
                ..sample
            });
            assert!(!record.sample(frame(true), end));
            assert_eq!(record.jumps(), 0);
            assert!(record.text().contains("latest moved 1000"));
        }

        #[test]
        fn a_centred_row_keeps_its_place_in_the_view() {
            let mut record = scrolled("aaaa", 100.);
            // Its first frame centred is not measured.
            assert!(!record.sample(centring(4), holding(at("aaaa", -500.), row("cccc", 280.))));
            // Kept in the middle as the view loses height.
            let shorter = Frame {
                height: 500.,
                ..centring(4)
            };
            let in_shorter = view("aaaa", -550., "zzzz", 500.);
            assert!(!record.sample(shorter.clone(), holding(in_shorter, row("cccc", 230.))));
            assert_eq!(record.jumps(), 0);
            // Kept at the top, taller than the view.
            let tall = |top| {
                holding(
                    view("aaaa", -550., "zzzz", 500.),
                    Row {
                        height: 900.,
                        ..row("dddd", top)
                    },
                )
            };
            let taller = Frame {
                height: 500.,
                ..centring(5)
            };
            assert!(!record.sample(taller.clone(), tall(0.)));
            assert!(!record.sample(taller.clone(), tall(0.)));
            assert_eq!(record.jumps(), 0);
            // Moving from every place it can be held at is a jump.
            assert!(record.sample(taller, tall(-60.)));
            assert_eq!(record.jumps(), 1);
            // Let go by the wheel, the first row is compared again.
            record.moved("wheel", 30.);
            assert!(!record.sample(frame(false), view("aaaa", -580., "zzzz", 500.)));
            assert_eq!(record.jumps(), 1);
        }

        #[test]
        fn keeping_the_bottom_edge_is_meant() {
            let mut record = scrolled("aaaa", 100.);
            record.moved("bottom edge kept", 100.);
            let shorter = Frame {
                height: 500.,
                ..frame(false)
            };
            assert!(!record.sample(shorter.clone(), view("aaaa", 0., "zzzz", 500.)));
            assert_eq!(record.jumps(), 0);
            // The view losing height again without the list's word is a jump.
            let shortest = Frame {
                height: 400.,
                ..frame(false)
            };
            assert!(record.sample(shortest, view("aaaa", -100., "zzzz", 400.)));
            assert_eq!(record.jumps(), 1);
        }

        #[test]
        fn the_holds_and_the_view_changing_are_noted() {
            let mut record = scrolled("aaaa", 100.);
            record.sample(frame(true), at("aaaa", 100.));
            record.sample(frame(false), at("aaaa", 100.));
            record.sample(centring(4), at("aaaa", 100.));
            record.sample(frame(false), at("aaaa", 100.));
            let shorter = Frame {
                height: 500.,
                ..frame(false)
            };
            record.sample(shorter, at("aaaa", 100.));
            let text = record.text();
            for noted in [
                "pinned to the end",
                "let go of the end",
                "holding row 4 centred",
                "centred row let go",
                "viewport 600->500",
            ] {
                assert!(text.contains(noted), "{noted} in {text}");
            }
            assert_eq!(record.jumps(), 0);
        }

        #[test]
        fn the_window_changing_is_noted() {
            let mut record = scrolled("aaaa", 100.);
            let more = Frame {
                rows: 60,
                first: Some("0099".to_string()),
                ..frame(false)
            };
            assert!(!record.sample(more, at("aaaa", 100.)));
            assert!(record.text().contains("rows 10->60 first 0001->0099"));
        }

        #[test]
        fn the_record_keeps_the_latest_and_the_first_jumps_surroundings() {
            let mut record = scrolled("aaaa", 100.);
            for at in 0..100 {
                record.note(format!("before {at}"));
            }
            assert!(record.sample(frame(false), at("aaaa", 200.)));
            for at in 0..20 {
                record.note(format!("after {at}"));
            }
            assert!(record.sample(frame(false), at("aaaa", 300.)));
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
