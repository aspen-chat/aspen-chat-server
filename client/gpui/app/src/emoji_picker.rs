//! The emoji picker (`EmojiPicker.tsx`, over `emoji-picker-react`): every unicode emoji by
//! category, named in the reader's language (`core::emoji::data`), a search of those names, skin
//! tones, and a community's own emoji in a section of their own ahead of the rest (none in a
//! DM). It fills the width it is given with as many whole 40-pixel emoji as fit, a heading
//! above each category, and draws only the rows in view.
//!
//! A pick is told as `Picked`, with the emoji as a message or a reaction names it: a glyph in
//! the skin tone chosen, or a custom emoji's reference (`<:id>`). Escape anywhere in it is told
//! as `Closed`. The keyboard works from the search field: the arrow keys move through the emoji
//! (Up from the first row goes back to the text), and Enter picks the one chosen, or none, so
//! Enter there never reaches a message box.
//!
//! The skin tone chosen is the app's, for every picker, while it runs.

use crate::custom_emoji::Glyph;
use aspen_client_core::emoji::data::{self, Names, SkinTone, picker_finds};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, CustomEmojiId};
use gpui_kit::component::input::{
    Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveLeft, MoveRight, MoveUp,
};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// The room an emoji takes, a row's height, and a heading's.
const CELL: Pixels = px(40.);
/// The size an emoji is drawn at within its room.
const GLYPH: Pixels = px(26.);
/// How many emoji a row holds before the picker has been measured.
const DEFAULT_COLUMNS: usize = 8;

/// What the picker tells whoever holds it.
pub enum PickerEvent {
    Picked(String),
    Closed,
}

/// The skin tone every picker draws in.
#[derive(Default)]
struct ChosenTone(SkinTone);

impl Global for ChosenTone {}

/// One emoji the picker offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pickable {
    /// By its place in `data::all()`.
    Unicode(usize),
    Custom(CustomEmojiId),
}

/// A category and the emoji shown in it.
struct Section {
    heading: String,
    cells: Vec<Pickable>,
}

/// One row of the list: a section's heading, or a run of its emoji.
#[derive(Debug, Clone, Copy)]
enum Line {
    Heading(usize),
    Cells {
        section: usize,
        start: usize,
        end: usize,
    },
}

pub struct EmojiPicker {
    sync: Sync,
    community: Option<CommunityId>,
    search: Entity<InputState>,
    scroll: UniformListScrollHandle,
    /// How many emoji a row holds, as last measured.
    columns: usize,
    /// The width last measured, which a drawing sets for the next.
    measured: Rc<Cell<Pixels>>,
    choosing_tone: bool,
    /// The emoji the arrow keys chose, by its place among those shown; `None` while the keys
    /// edit the search.
    active: Option<usize>,
    /// The unicode emoji the last search found, by its text.
    found: Option<(String, Vec<usize>)>,
    _search_events: Subscription,
}

impl EventEmitter<PickerEvent> for EmojiPicker {}

impl EmojiPicker {
    pub fn new(
        sync: Sync,
        community: Option<CommunityId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr::emoji_search()));
        let search_events = cx.subscribe(&search, |picker, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                picker.active = None;
                picker.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        });
        EmojiPicker {
            sync,
            community,
            search,
            scroll: UniformListScrollHandle::new(),
            columns: DEFAULT_COLUMNS,
            measured: Rc::new(Cell::new(Pixels::ZERO)),
            choosing_tone: false,
            active: None,
            found: None,
            _search_events: search_events,
        }
    }

    fn tone(cx: &App) -> SkinTone {
        cx.try_global::<ChosenTone>()
            .map(|chosen| chosen.0)
            .unwrap_or_default()
    }

    /// The sections shown: the community's emoji, then each category, each holding what the
    /// search finds (everything, with none), and those it leaves empty left out.
    fn sections(&mut self, names: &Names, cx: &App) -> Vec<Section> {
        let search = self.search.read(cx).value().trim().to_lowercase();
        let found = match &self.found {
            Some((searched, found)) if *searched == search => found.clone(),
            Some(_) | None => {
                let found: Vec<usize> = (0..data::all().len())
                    .filter(|at| search.is_empty() || picker_finds(&names.emoji[*at], &search))
                    .collect();
                self.found = Some((search.clone(), found.clone()));
                found
            }
        };
        let mut sections = Vec::new();
        let store = self.sync.store();
        if let Some(community) = self.community {
            let cells: Vec<Pickable> = store
                .custom_emoji(community)
                .into_iter()
                .filter(|emoji| search.is_empty() || emoji.name.to_lowercase().contains(&search))
                .map(|emoji| Pickable::Custom(emoji.id))
                .collect();
            if !cells.is_empty() {
                sections.push(Section {
                    heading: tr::emoji::custom_category(),
                    cells,
                });
            }
        }
        let all = data::all();
        for (category, heading) in names.headings.iter().enumerate() {
            let cells: Vec<Pickable> = found
                .iter()
                .filter(|at| all[**at].category == category)
                .map(|at| Pickable::Unicode(*at))
                .collect();
            if !cells.is_empty() {
                sections.push(Section {
                    heading: heading.clone(),
                    cells,
                });
            }
        }
        sections
    }

    fn lines(&self, sections: &[Section]) -> Vec<Line> {
        let mut lines = Vec::new();
        for (at, section) in sections.iter().enumerate() {
            lines.push(Line::Heading(at));
            let mut start = 0;
            while start < section.cells.len() {
                let end = (start + self.columns).min(section.cells.len());
                lines.push(Line::Cells {
                    section: at,
                    start,
                    end,
                });
                start = end;
            }
        }
        lines
    }

    /// What a pick of `cell` tells: its glyph in the chosen tone, or a custom emoji's reference.
    fn picked(cell: Pickable, tone: SkinTone) -> String {
        match cell {
            Pickable::Unicode(at) => data::all()[at].in_tone(tone).to_owned(),
            Pickable::Custom(id) => format!("<:{}>", id.0),
        }
    }

    fn pick(&mut self, cell: Pickable, cx: &mut Context<Self>) {
        cx.emit(PickerEvent::Picked(Self::picked(cell, Self::tone(cx))));
    }

    /// Moves the chosen emoji by `step` along the emoji shown, or by rows with `by_rows`.
    fn step(&mut self, step: isize, by_rows: bool, cx: &mut Context<Self>) -> bool {
        let names = data::names(i18n::shown().emoji);
        let sections = self.sections(names, cx);
        let lines = self.lines(&sections);
        let count: usize = sections.iter().map(|section| section.cells.len()).sum();
        if count == 0 {
            return false;
        }
        let next = match (self.active, by_rows) {
            (None, _) if step > 0 => Some(0),
            (None, _) => return false,
            (Some(at), false) => {
                Some((at as isize + step).clamp(0, count as isize - 1) as usize)
            }
            (Some(at), true) => row_step(&lines, &sections, at, step),
        };
        self.active = next;
        if let Some(at) = next
            && let Some(line) = line_of(&lines, &sections, at)
        {
            self.scroll.scroll_to_item(line, ScrollStrategy::Nearest);
        }
        cx.notify();
        true
    }

    fn pick_active(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.active else {
            return;
        };
        let names = data::names(i18n::shown().emoji);
        let sections = self.sections(names, cx);
        if let Some(cell) = sections
            .iter()
            .flat_map(|section| section.cells.iter())
            .nth(at)
        {
            self.pick(*cell, cx);
        }
    }

    /// The row of a section's heading, or of its emoji.
    fn draw_line(
        &self,
        line: Line,
        sections: &[Section],
        names: &Names,
        before: &[usize],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        match line {
            Line::Heading(section) => div()
                .id(("emoji-heading", section))
                .role(Role::Heading)
                .h(CELL)
                .px_2()
                .flex()
                .items_center()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(sections[section].heading.clone())
                .into_any_element(),
            Line::Cells {
                section,
                start,
                end,
            } => {
                let tone = Self::tone(cx);
                let store = self.sync.store();
                let loopback = self.sync.client().loopback_plain_text();
                let cells = sections[section].cells[start..end]
                    .iter()
                    .enumerate()
                    .map(|(offset, cell)| {
                        let place = before[section] + start + offset;
                        let chosen = self.active == Some(place);
                        let (label, shown) = match *cell {
                            Pickable::Unicode(at) => (
                                names.emoji[at].last().cloned().unwrap_or_default(),
                                div()
                                    .text_size(GLYPH)
                                    .line_height(CELL)
                                    .child(data::all()[at].in_tone(tone))
                                    .into_any_element(),
                            ),
                            Pickable::Custom(id) => {
                                let glyph =
                                    Glyph::of(id, self.community, &store, &self.sync, loopback);
                                (
                                    glyph.spoken(),
                                    div().size(GLYPH).child(glyph.draw(cx)).into_any_element(),
                                )
                            }
                        };
                        let cell = *cell;
                        div()
                            .id(("emoji", place))
                            .role(Role::ListBoxOption)
                            .aria_label(label)
                            .aria_selected(chosen)
                            .when(chosen, |cell| cell.aria_active_descendant())
                            .flex_none()
                            .size(CELL)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .when(chosen, |cell| cell.bg(theme.selection))
                            .hover(|cell| cell.bg(theme.accent))
                            // A press picks without taking the keyboard from where it is.
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.prevent_default()
                            })
                            .on_click(cx.listener(move |picker, _, _, cx| picker.pick(cell, cx)))
                            .child(shown)
                            .test_support()
                    });
                h_flex().h(CELL).children(cells).into_any_element()
            }
        }
    }

    /// The buttons that go to each category, each its first emoji, the chosen one marked.
    fn categories(&self, sections: &[Section], lines: &[Line], cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let top = (self
            .scroll
            .0
            .borrow()
            .base_handle
            .offset()
            .y
            .abs()
            / CELL)
            .floor() as usize;
        let showing = match lines.get(top) {
            Some(Line::Heading(section) | Line::Cells { section, .. }) => *section,
            None => 0,
        };
        let store = self.sync.store();
        let loopback = self.sync.client().loopback_plain_text();
        let buttons = sections.iter().enumerate().map(|(at, section)| {
            let heading_line = lines
                .iter()
                .position(|line| matches!(line, Line::Heading(s) if *s == at))
                .unwrap_or(0);
            let first = match section.cells.first() {
                Some(Pickable::Unicode(at)) => div()
                    .text_size(px(18.))
                    .child(data::all()[*at].glyph)
                    .into_any_element(),
                Some(Pickable::Custom(id)) => div()
                    .size(px(18.))
                    .child(Glyph::of(*id, self.community, &store, &self.sync, loopback).draw(cx))
                    .into_any_element(),
                None => div().into_any_element(),
            };
            let current = at == showing;
            div()
                .id(("emoji-category", at))
                .role(Role::Button)
                .aria_label(section.heading.clone())
                .aria_selected(current)
                .size_8()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .border_b_2()
                .border_color(if current {
                    theme.primary
                } else {
                    gpui_kit::transparent_black()
                })
                .hover(|button| button.bg(theme.accent))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |picker, _, _, cx| {
                    picker.scroll.scroll_to_item(heading_line, ScrollStrategy::Top);
                    cx.notify();
                }))
                .child(first)
                .test_support()
        });
        h_flex().gap_0p5().px_1().children(buttons)
    }

    /// The skin tone control: the chosen tone's hand, which opens the six to choose from.
    fn tones(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let chosen = Self::tone(cx);
        let hand = data::all()
            .iter()
            .find(|emoji| emoji.glyph == "✋")
            .expect("the picker has a raised hand");
        let button = |tone: SkinTone, at: usize| {
            let glyph = hand.in_tone(tone);
            div()
                .id(("skin-tone", at))
                .role(Role::Button)
                .aria_label(glyph)
                .aria_selected(tone == chosen)
                .size_8()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .text_size(px(20.))
                .hover(|button| button.bg(theme.accent))
                .when(tone == chosen, |button| button.bg(theme.selection))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .child(glyph)
        };
        if !self.choosing_tone {
            return button(chosen, 0)
                .on_click(cx.listener(|picker, _, _, cx| {
                    picker.choosing_tone = true;
                    cx.notify();
                }))
                .test_support()
                .into_any_element();
        }
        h_flex()
            .children(SkinTone::ALL.into_iter().enumerate().map(|(at, tone)| {
                button(tone, at)
                    .on_click(cx.listener(move |picker, _, _, cx| {
                        cx.set_global(ChosenTone(tone));
                        picker.choosing_tone = false;
                        cx.notify();
                    }))
                    .test_support()
            }))
            .into_any_element()
    }
}

/// The emoji `step` rows above or below emoji `at`, in its column where that row has one; `None`
/// above the first row, which gives the keys back to the search.
fn row_step(lines: &[Line], sections: &[Section], at: usize, step: isize) -> Option<usize> {
    let line = line_of(lines, sections, at)?;
    let Line::Cells { start, .. } = lines[line] else {
        return Some(at);
    };
    let column = position_in(sections, at).map_or(0, |(_, offset)| offset - start);
    let mut next = line as isize;
    loop {
        next += step.signum();
        if next < 0 {
            return None;
        }
        match lines.get(next as usize) {
            None => return Some(at),
            Some(Line::Heading(_)) => {}
            Some(Line::Cells {
                section,
                start,
                end,
            }) => {
                let before: usize = sections[..*section]
                    .iter()
                    .map(|section| section.cells.len())
                    .sum();
                return Some(before + (start + column).min(end - 1));
            }
        }
    }
}

/// Which section emoji `at` is in, and its place there.
fn position_in(sections: &[Section], mut at: usize) -> Option<(usize, usize)> {
    for (section, shown) in sections.iter().enumerate() {
        if at < shown.cells.len() {
            return Some((section, at));
        }
        at -= shown.cells.len();
    }
    None
}

/// The line emoji `at` is drawn on.
fn line_of(lines: &[Line], sections: &[Section], at: usize) -> Option<usize> {
    let (section, offset) = position_in(sections, at)?;
    lines.iter().position(|line| {
        matches!(line, Line::Cells { section: s, start, end } if *s == section && (*start..*end).contains(&offset))
    })
}

impl Render for EmojiPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names = data::names(i18n::shown().emoji);
        let measured = self.measured.get();
        if measured > Pixels::ZERO {
            self.columns = ((measured / CELL).floor() as usize).max(1);
        }
        let sections = self.sections(names, cx);
        let lines = Rc::new(self.lines(&sections));
        let before: Vec<usize> = sections
            .iter()
            .scan(0, |sum, section| {
                let at = *sum;
                *sum += section.cells.len();
                Some(at)
            })
            .collect();
        let categories = self.categories(&sections, &lines, cx);
        let tones = self.tones(cx);
        let theme = cx.theme();
        let shown_lines = lines.clone();
        let list = uniform_list(
            "emoji-list",
            lines.len(),
            cx.processor(move |picker, range: std::ops::Range<usize>, _, cx| {
                let names = data::names(i18n::shown().emoji);
                let sections = picker.sections(names, cx);
                range
                    .map(|at| picker.draw_line(shown_lines[at], &sections, names, &before, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let measure = self.measured.clone();
        let this = cx.entity().downgrade();
        v_flex()
            .id("emoji-picker")
            .size_full()
            .bg(theme.popover)
            .capture_action(cx.listener(|picker, _: &MoveDown, _, cx| {
                if picker.step(1, true, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|picker, _: &MoveUp, _, cx| {
                if picker.active.is_some() {
                    picker.step(-1, true, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|picker, _: &MoveRight, _, cx| {
                if picker.active.is_some() {
                    picker.step(1, false, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|picker, _: &MoveLeft, _, cx| {
                if picker.active.is_some() {
                    picker.step(-1, false, cx);
                    cx.stop_propagation();
                }
            }))
            // Enter picks the emoji chosen, if any, and goes no further.
            .capture_action(cx.listener(|picker, _: &Enter, _, cx| {
                picker.pick_active(cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                cx.emit(PickerEvent::Closed);
                cx.stop_propagation();
            }))
            .child(
                h_flex()
                    .gap_1()
                    .p_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.search).aria_label(tr::emoji_search())),
                    )
                    .child(tones),
            )
            .child(categories)
            .child(
                div()
                    .id("emoji-grid")
                    .role(Role::ListBox)
                    .aria_label(tr::emoji::insert())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(
                        canvas(
                            move |bounds, window, cx| {
                                if measure.get() != bounds.size.width {
                                    measure.set(bounds.size.width);
                                    let this = this.clone();
                                    window.defer(cx, move |_, cx| {
                                        let _ = this.update(cx, |_, cx| cx.notify());
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    ),
            )
    }
}
