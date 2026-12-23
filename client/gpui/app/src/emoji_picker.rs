//! The emoji picker (`EmojiPicker.tsx`, over `emoji-picker-react`): every unicode emoji by
//! category, named in the reader's language (`core::emoji::data`), a search of those names, skin
//! tones, and a community's own emoji in a section of their own ahead of the rest (none in a
//! DM), after the emoji this device picked most, in a section of their own first
//! (`core::emoji::frequent`). It fills the width it is given with as many whole 40-pixel emoji
//! as fit, a heading above each category, and draws only the rows in view.
//!
//! It is shown three ways ([`Placement`]). Docked below a message box as its emoji keyboard
//! (`composer::keyboard`), it stays for as many picks as are made and leaves its search
//! unfocused. Anywhere else a pick closes it, as it does the TypeScript client's: on a touch
//! screen it is a sheet across the bottom ([`open_sheet`]), its search unfocused so the
//! on-screen keyboard does not rise over the emoji, and elsewhere a popover by the control that
//! opened it ([`popover`]) or a dialog (`reactions::pick_reaction`), eight emoji wide, its search
//! taking the keyboard. Each pick goes to its holder's callback as a [`PickedEmoji`]; Escape
//! anywhere in it closes it. The keyboard works from the search field: the arrow keys move
//! through the emoji (Up from the first row goes back to the text), and Enter picks the one
//! chosen, or none, so Enter there never reaches a message box.
//!
//! The skin tone chosen is the app's, for every picker, while it runs.

use crate::bottom_sheet;
use crate::custom_emoji::Glyph;
use crate::fonts;
use crate::icons::Icon;
use crate::layout::{FINGER_BUTTON, touch_only};
use crate::theme::ActiveTokens as _;
use aspen_client_core::emoji::data::{self, Category, Names, SkinTone, picker_finds};
use aspen_client_core::emoji::frequent::{self, Frequent};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, CustomEmojiId};
use gpui_kit::component::Size as FieldSize;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{
    Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveLeft, MoveRight, MoveUp,
};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme, WindowExt as _, h_flex, v_flex};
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
/// The search field's frame, which wears its border.
pub const SEARCH_ID: &str = "emoji-search";
/// A popover's or a dialog's picker: eight emoji across with its padding, and
/// `EmojiPicker`'s own height.
pub(crate) const POPOVER_WIDTH: Pixels = px(352.);
pub(crate) const POPOVER_HEIGHT: Pixels = px(384.);
/// The tallest a sheet's picker is, and the most of the window's height it takes
/// (`EmojiPickerOverlay.tsx`).
const SHEET_MAX_HEIGHT: Pixels = px(440.);
const SHEET_SHARE: f32 = 0.6;

/// An emoji picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickedEmoji {
    /// A unicode emoji's glyph, in the skin tone chosen.
    Unicode(String),
    Custom(CustomEmojiId),
}

impl PickedEmoji {
    /// The emoji as a message's text or a reaction names it: its glyph, or a custom emoji's
    /// reference (`<:id>`).
    pub fn reference(&self) -> String {
        match self {
            PickedEmoji::Unicode(glyph) => glyph.clone(),
            PickedEmoji::Custom(id) => format!("<:{}>", id.0),
        }
    }
}

/// What a pick does.
pub type OnPick = Rc<dyn Fn(PickedEmoji, &mut Window, &mut App)>;
/// What closing the picker (Escape in it) does.
pub type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;
/// What taking a chosen emoji off does.
pub type OnClear = Rc<dyn Fn(&mut Window, &mut App)>;

/// How the picker is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Across a message box's width below it, staying for several picks.
    Docked,
    /// In a popover or a dialog, which a pick closes.
    Popover,
    /// Across a touch screen's sheet, which a pick closes: as wide as whole emoji fill, in its
    /// middle.
    Sheet,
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
    /// A unicode emoji picked before, by its place in `data::all()`, as `glyph`, the tone it was
    /// picked in, which it is drawn in while the chosen tone is none.
    Picked {
        at: usize,
        glyph: &'static str,
    },
    Custom(CustomEmojiId),
}

impl Pickable {
    /// The emoji it is drawn as, and picked as, while `tone` is chosen.
    fn shown(self, tone: SkinTone) -> Frequent {
        match self {
            Pickable::Custom(id) => Frequent::Custom(id),
            Pickable::Unicode(at) => Frequent::Unicode {
                at,
                glyph: data::all()[at].in_tone(tone),
            },
            Pickable::Picked { at, glyph } => Frequent::Unicode {
                at,
                glyph: match tone {
                    SkinTone::Neutral => glyph,
                    SkinTone::Light
                    | SkinTone::MediumLight
                    | SkinTone::Medium
                    | SkinTone::MediumDark
                    | SkinTone::Dark => data::all()[at].in_tone(tone),
                },
            },
        }
    }
}

/// A category and the emoji shown in it.
struct Section {
    kind: Kind,
    heading: String,
    cells: Vec<Pickable>,
}

/// Which emoji a section holds.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Frequent,
    Community,
    Unicode(Category),
}

impl Kind {
    /// What its button is drawn as: `emoji-picker-react`'s line drawing of each, in Phosphor's.
    fn icon(self) -> Icon {
        match self {
            Kind::Frequent => Icon::Clock,
            Kind::Community => Icon::SmileySticker,
            Kind::Unicode(category) => match category {
                Category::SmileysPeople => Icon::Smiley,
                Category::AnimalsNature => Icon::Cat,
                Category::FoodDrink => Icon::Hamburger,
                Category::TravelPlaces => Icon::Bus,
                Category::Activities => Icon::TennisBall,
                Category::Objects => Icon::TShirt,
                Category::Symbols => Icon::MusicNotes,
                Category::Flags => Icon::Flag,
            },
        }
    }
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
    on_pick: OnPick,
    on_close: OnClose,
    community: Option<CommunityId>,
    placement: Placement,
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

impl EmojiPicker {
    /// A picker of `community`'s emoji too (none in a DM), shown as `placement` says, each pick
    /// handed to `on_pick`.
    pub fn new(
        sync: Sync,
        community: Option<CommunityId>,
        placement: Placement,
        on_pick: OnPick,
        on_close: OnClose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr::emoji_search()));
        // In a popover the search takes the keyboard; docked, the box keeps it, and on a touch
        // screen it would bring the on-screen keyboard up over the emoji. The search takes it once
        // what opens the picker has run, so a dialog holding it remembers the focus it was
        // opened from, not the search, to give back on closing.
        if placement == Placement::Popover {
            let search = search.downgrade();
            window.defer(cx, move |window, cx| {
                let _ = search.update(cx, |search, cx| search.focus(window, cx));
            });
        }
        let search_events = cx.subscribe(&search, |picker, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                picker.active = None;
                picker.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        });
        EmojiPicker {
            sync,
            on_pick,
            on_close,
            community,
            placement,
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

    /// The sections shown: the emoji picked most, the community's emoji, then each category, each
    /// holding what the search finds (everything, with none), and those it leaves empty left out.
    /// A custom emoji picked before is among those picked most only while it is the community's.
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
        let community: Vec<_> = self
            .community
            .map(|community| store.custom_emoji(community))
            .unwrap_or_default()
            .into_iter()
            .filter(|emoji| search.is_empty() || emoji.name.to_lowercase().contains(&search))
            .collect();
        let storage = self.sync.preferences().storage();
        let picked: Vec<Pickable> = frequent::read(&*storage)
            .into_iter()
            .filter_map(|picked| match picked {
                Frequent::Unicode { at, glyph } => (search.is_empty()
                    || picker_finds(&names.emoji[at], &search))
                .then_some(Pickable::Picked { at, glyph }),
                Frequent::Custom(id) => community
                    .iter()
                    .any(|emoji| emoji.id == id)
                    .then_some(Pickable::Custom(id)),
            })
            .collect();
        if !picked.is_empty() {
            sections.push(Section {
                kind: Kind::Frequent,
                heading: capitalized(&names.frequent),
                cells: picked,
            });
        }
        if self.community.is_some() {
            let cells: Vec<Pickable> = community
                .iter()
                .map(|emoji| Pickable::Custom(emoji.id))
                .collect();
            if !cells.is_empty() {
                sections.push(Section {
                    kind: Kind::Community,
                    heading: capitalized(&tr::emoji::custom_category()),
                    cells,
                });
            }
        }
        let all = data::all();
        for category in Category::ALL {
            let cells: Vec<Pickable> = found
                .iter()
                .filter(|at| all[**at].category == category)
                .map(|at| Pickable::Unicode(*at))
                .collect();
            if !cells.is_empty() {
                sections.push(Section {
                    kind: Kind::Unicode(category),
                    heading: capitalized(names.heading(category)),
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

    /// What a pick of `cell` hands on: its glyph as drawn in the chosen tone, or the custom emoji.
    fn picked(cell: Pickable, tone: SkinTone) -> PickedEmoji {
        match cell.shown(tone) {
            Frequent::Unicode { glyph, .. } => PickedEmoji::Unicode(glyph.to_owned()),
            Frequent::Custom(id) => PickedEmoji::Custom(id),
        }
    }

    /// Hands on a pick of `cell`, and counts it among the emoji picked most, as drawn, as
    /// `emoji-picker-react` counts a click.
    fn pick(&mut self, cell: Pickable, window: &mut Window, cx: &mut Context<Self>) {
        let tone = Self::tone(cx);
        let picked = Self::picked(cell, tone);
        frequent::record(&*self.sync.preferences().storage(), cell.shown(tone));
        cx.notify();
        let on_pick = self.on_pick.clone();
        // Handed on once this update is done, since the holder may let the picker go.
        window.defer(cx, move |window, cx| on_pick(picked, window, cx));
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
            (Some(at), false) => Some((at as isize + step).clamp(0, count as isize - 1) as usize),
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

    fn pick_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            self.pick(*cell, window, cx);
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
                // Said by the group of its first row: a list box holds nothing but options and
                // groups of them.
                .aria_hidden(true)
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
                let cells =
                    sections[section].cells[start..end]
                        .iter()
                        .enumerate()
                        .map(|(offset, cell)| {
                            let place = before[section] + start + offset;
                            let chosen = self.active == Some(place);
                            let (label, shown) = match cell.shown(tone) {
                                Frequent::Unicode { at, glyph } => (
                                    names.emoji[at].last().cloned().unwrap_or_default(),
                                    div()
                                        .font(fonts::emoji_unscaled(cx))
                                        .text_size(GLYPH)
                                        .line_height(CELL)
                                        .child(glyph)
                                        .into_any_element(),
                                ),
                                Frequent::Custom(id) => {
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
                                .when(chosen, |cell| cell.bg(theme.list_active))
                                .hover(|cell| cell.bg(theme.accent))
                                // A press picks without taking the keyboard from where it is.
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.prevent_default()
                                })
                                .on_click(cx.listener(move |picker, _, window, cx| {
                                    picker.pick(cell, window, cx)
                                }))
                                .child(shown)
                                .test_support()
                        });
                h_flex()
                    .id(("emoji-row", before[section] + start))
                    .role(Role::Group)
                    .when(start == 0, |row| {
                        row.aria_label(sections[section].heading.clone())
                    })
                    .h(CELL)
                    .children(cells)
                    .test_support()
                    .into_any_element()
            }
        }
    }

    /// The buttons that go to each category, each its line drawing, muted but for the one shown
    /// and the one under the pointer, which are in the accent (`emoji-picker-react`'s `catBtn`).
    fn categories(&self, sections: &[Section], lines: &[Line], cx: &mut Context<Self>) -> Div {
        let tokens = cx.tokens();
        let (accent, muted): (Hsla, Hsla) = (tokens.accent.into(), tokens.ink_muted.into());
        let top = (self.scroll.0.borrow().base_handle.offset().y.abs() / CELL).floor() as usize;
        let showing = match lines.get(top) {
            Some(Line::Heading(section) | Line::Cells { section, .. }) => *section,
            None => 0,
        };
        let buttons = sections.iter().enumerate().map(|(at, section)| {
            let heading_line = lines
                .iter()
                .position(|line| matches!(line, Line::Heading(s) if *s == at))
                .unwrap_or(0);
            let current = at == showing;
            div()
                .id(("emoji-category", at))
                .role(Role::Button)
                .aria_label(section.heading.clone())
                .aria_selected(current)
                .size_8()
                // Across the whole width under a finger, so none is narrower than it.
                .when(touch_only(), |button| button.flex_1())
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .tab_index(0)
                .border_2()
                .border_color(gpui_kit::transparent_black())
                .text_color(if current { accent } else { muted })
                .hover(|button| button.text_color(accent))
                .focus_visible(|button| button.border_color(accent))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |picker, _, _, cx| {
                    picker
                        .scroll
                        .scroll_to_item(heading_line, ScrollStrategy::Top);
                    cx.notify();
                }))
                .child(section.kind.icon().sized(24.))
                .test_support()
        });
        // Spread across the picker's width, as `emoji-picker-react`'s are.
        h_flex().justify_around().gap_0p5().px_1().children(buttons)
    }

    /// The skin tone control: the chosen tone's swatch, which opens the six to choose from, each
    /// named as the hand in it is. Under a finger each is a finger button 8px from the next, so
    /// the six answer a finger without their touch areas overlapping; the swatch stays 15px, as
    /// `emoji-picker-react` draws it.
    fn tones(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let edge = cx.tokens().ink_muted;
        let chosen = Self::tone(cx);
        let choosing = self.choosing_tone;
        let finger = touch_only();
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
                .map(|button| {
                    if finger {
                        button.size(FINGER_BUTTON)
                    } else {
                        button.size_8()
                    }
                })
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .tab_index(0)
                .hover(|button| button.bg(theme.accent))
                .focus_visible(|button| button.bg(theme.accent))
                // Among the six, the chosen one is marked.
                .when(choosing && tone == chosen, |button| {
                    button.bg(theme.list_active)
                })
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .child(
                    div()
                        .size(px(15.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(edge)
                        .bg(swatch(tone)),
                )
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
            .when(finger, |tones| tones.gap(FINGER_TONE_GAP))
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

/// The room between two skin tones under a finger.
const FINGER_TONE_GAP: Pixels = px(8.);

/// The search field's magnifier.
const SEARCH_ICON: Pixels = px(16.);

/// The room around the search row's field and tones (`p_1`), and between them (`gap_1`).
const SEARCH_ROW_INSET: Pixels = px(4.);

/// Whether the search field keeps its icon and its whole placeholder beside the six skin tones
/// under a finger, in a search row `row` wide. Where it does not, the six lie over it, as
/// `emoji-picker-react`'s do where its row lacks the room for them. The field's own room is a
/// medium field's: its padding at each side, its 1px border, and the 6px between its icon and
/// its text.
fn search_beside_tones(row: Pixels, window: &Window) -> bool {
    let style = window.text_style();
    let placeholder = tr::emoji_search();
    let size = rems(1.).to_pixels(window.rem_size());
    let run = style.to_run(placeholder.len());
    let words = window
        .text_system()
        .shape_line(placeholder.into(), size, &[run], None)
        .width;
    let field = FieldSize::Medium.input_px() * 2. + px(2.) + SEARCH_ICON + px(6.) + words;
    let tones = FINGER_BUTTON * SkinTone::ALL.len() as f32
        + FINGER_TONE_GAP * (SkinTone::ALL.len() - 1) as f32;
    row - SEARCH_ROW_INSET * 3. - tones >= field
}

/// The colour `emoji-picker-react` shows `tone` as (its `epr-tone-*` styles).
fn swatch(tone: SkinTone) -> Rgba {
    rgb(match tone {
        SkinTone::Neutral => 0xffd225,
        SkinTone::Light => 0xffdfbd,
        SkinTone::MediumLight => 0xe9c197,
        SkinTone::Medium => 0xc88e62,
        SkinTone::MediumDark => 0xa86637,
        SkinTone::Dark => 0x60463a,
    })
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names = data::names(i18n::shown().emoji);
        let measured = self.measured.get();
        if measured > Pixels::ZERO {
            self.columns = ((measured / CELL).floor() as usize).max(1);
        }
        let sheet = self.placement == Placement::Sheet && measured > Pixels::ZERO;
        let row = if sheet {
            CELL * self.columns as f32
        } else {
            measured
        };
        // Under a finger the six tones open over the search field where it would not keep its
        // icon and whole placeholder beside them; the field stays as it was, and nothing moves.
        let overlaid = self.choosing_tone
            && touch_only()
            && measured > Pixels::ZERO
            && !search_beside_tones(row, window);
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
        let tokens = cx.tokens();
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
        // The width the picker is given, which is the grid's too unless it is narrower than that.
        let measuring = canvas(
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
        .size_full();
        let picker = v_flex()
            .id("emoji-picker")
            .size_full()
            .when(sheet, |picker| picker.w(row).mx_auto())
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
            .capture_action(cx.listener(|picker, _: &Enter, window, cx| {
                picker.pick_active(window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|picker, _: &Escape, window, cx| {
                let on_close = picker.on_close.clone();
                window.defer(cx, move |window, cx| on_close(window, cx));
                cx.stop_propagation();
            }))
            .child(
                h_flex()
                    .relative()
                    .gap(SEARCH_ROW_INSET)
                    .p(SEARCH_ROW_INSET)
                    .child(
                        div().flex_1().min_w_0().child(
                            // Ringed in the accent at rest as well as focused, on the plain
                            // surface and rounded 8px, as the TypeScript client's
                            // `--epr-search-*` variables draw it.
                            Input::new(&self.search)
                                .id(SEARCH_ID)
                                .prefix(Icon::MagnifyingGlass.sized(f32::from(SEARCH_ICON)))
                                .aria_label(tr::emoji_search())
                                .bg(tokens.surface)
                                .border_color(tokens.accent)
                                .rounded(px(8.)),
                        ),
                    )
                    .map(|row| {
                        if overlaid {
                            // The closed swatch's place is kept, and the six lie over the field
                            // from the row's end, on the picker's ground.
                            row.child(div().flex_none().size(FINGER_BUTTON)).child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .right(SEARCH_ROW_INSET)
                                    .flex()
                                    .items_center()
                                    .bg(theme.popover)
                                    .child(tones),
                            )
                        } else {
                            row.child(tones)
                        }
                    }),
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
                    .child(list),
            )
            .test_support();
        div().relative().size_full().child(measuring).child(picker)
    }
}

/// The picker in a sheet across the bottom of a touch screen, named `label` for assistive
/// technology, offering `community`'s emoji too (none in a DM). It closes on a pick, which then
/// goes to `on_pick`, and on `clearing`'s button under it.
pub fn open_sheet(
    label: SharedString,
    sync: Sync,
    community: Option<CommunityId>,
    on_pick: OnPick,
    clearing: Option<Rc<Clearing>>,
    window: &mut Window,
    cx: &mut App,
) {
    let picker = cx.new(|cx| {
        EmojiPicker::new(
            sync,
            community,
            Placement::Sheet,
            Rc::new(move |picked, window, cx| {
                window.close_dialog(cx);
                on_pick(picked, window, cx);
            }),
            Rc::new(|window, cx| window.close_dialog(cx)),
            window,
            cx,
        )
    });
    let scroll = picker.read(cx).scroll.clone();
    bottom_sheet::open(window, cx, label, move |sheet, window, _| {
        let scroll = scroll.clone();
        let height = (window.viewport_size().height * SHEET_SHARE).min(SHEET_MAX_HEIGHT);
        let clear = clearing.clone().map(|clearing| {
            h_flex().flex_none().child(
                Button::new("emoji-clear")
                    .outline()
                    .m_2()
                    .label(clearing.label.clone())
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        (clearing.on_clear)(window, cx);
                    }),
            )
        });
        sheet
            .bottom_sheet_scrolls_up(move |at, _| {
                let list = &scroll.0.borrow().base_handle;
                list.bounds().contains(&at) && list.offset().y < px(0.)
            })
            .child(div().flex_none().w_full().h(height).child(picker.clone()))
            .children(clear)
    });
}

/// The picker by `trigger`, named `label` for assistive technology, offering `community`'s emoji
/// too (none in a DM): pressing the trigger opens it in a popover, its search taking the
/// keyboard, or on a touch screen in a sheet ([`open_sheet`]). It hands a pick to `on_pick` and
/// closes, and closes on Escape or a press outside it. Each opening is a fresh picker, on every
/// category with no search. Call it in a view's render, `id` unique among what that view draws.
pub fn popover(
    id: impl Into<ElementId>,
    trigger: Button,
    label: impl Into<SharedString>,
    sync: Sync,
    community: Option<CommunityId>,
    on_pick: OnPick,
) -> AnyElement {
    popover_with(id, trigger, label.into(), sync, community, on_pick, None)
}

/// A way out of a choice of emoji with none chosen: its button's words, and what it does.
pub struct Clearing {
    pub label: SharedString,
    pub on_clear: OnClear,
}

/// [`popover`] choosing an emoji that may be none (`EmojiChoiceButton`): when `clearing` is
/// given, a button under the picker clears the choice and closes it.
pub fn choice_popover(
    id: impl Into<ElementId>,
    trigger: Button,
    label: impl Into<SharedString>,
    sync: Sync,
    on_pick: OnPick,
    clearing: Option<Clearing>,
) -> AnyElement {
    popover_with(
        id,
        trigger,
        label.into(),
        sync,
        None,
        on_pick,
        clearing.map(Rc::new),
    )
}

fn popover_with(
    id: impl Into<ElementId>,
    trigger: Button,
    label: SharedString,
    sync: Sync,
    community: Option<CommunityId>,
    on_pick: OnPick,
    clearing: Option<Rc<Clearing>>,
) -> AnyElement {
    if crate::layout::touch_only() {
        return trigger
            .on_click(move |_, window, cx| {
                open_sheet(
                    label.clone(),
                    sync.clone(),
                    community,
                    on_pick.clone(),
                    clearing.clone(),
                    window,
                    cx,
                )
            })
            .into_any_element();
    }
    Popover::new(id)
        .accessibility_label(label)
        .anchor(Anchor::BottomRight)
        .p_0()
        .trigger(trigger)
        .content(move |_, window, cx| {
            let held = window.use_keyed_state("emoji-picker", cx, |_, _| None);
            let picker = held.read(cx).clone().unwrap_or_else(|| {
                let state = cx.entity().downgrade();
                let (sync, on_pick, held_now) = (sync.clone(), on_pick.clone(), held.clone());
                let close = {
                    let (state, held) = (state.clone(), held.clone());
                    move |window: &mut Window, cx: &mut App| {
                        held.update(cx, |held, _| *held = None);
                        let _ = state
                            .update(cx, |state: &mut PopoverState, cx| state.dismiss(window, cx));
                    }
                };
                let close = Rc::new(close);
                let picker = cx.new(|cx| {
                    let close_on_pick = close.clone();
                    EmojiPicker::new(
                        sync,
                        community,
                        Placement::Popover,
                        Rc::new(move |picked, window, cx| {
                            on_pick(picked, window, cx);
                            close_on_pick(window, cx);
                        }),
                        close,
                        window,
                        cx,
                    )
                });
                held_now.update(cx, |held, _| *held = Some(picker.clone()));
                picker
            });
            let clear = clearing.clone().map(|clearing| {
                let state = cx.entity().downgrade();
                let held = held.clone();
                Button::new("emoji-clear")
                    .outline()
                    .m_2()
                    .label(clearing.label.clone())
                    .on_click(move |_, window, cx| {
                        (clearing.on_clear)(window, cx);
                        held.update(cx, |held, _| *held = None);
                        let _ = state
                            .update(cx, |state: &mut PopoverState, cx| state.dismiss(window, cx));
                    })
            });
            v_flex()
                .id("emoji-popover")
                .w(POPOVER_WIDTH)
                .child(div().w_full().h(POPOVER_HEIGHT).child(picker))
                .children(clear)
                .test_support()
        })
        .into_any_element()
}

/// A heading as the TypeScript client's picker shows it, which sets its data's lowercase
/// headings in CSS's `text-transform: capitalize`: each word's first letter in capitals.
fn capitalized(heading: &str) -> String {
    let mut word_start = true;
    let mut shown = String::with_capacity(heading.len());
    for letter in heading.chars() {
        if word_start && letter.is_alphabetic() {
            shown.extend(letter.to_uppercase());
        } else {
            shown.push(letter);
        }
        word_start = letter.is_whitespace();
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::capitalized;

    #[test]
    fn each_word_of_a_heading_is_capitalized() {
        assert_eq!(capitalized("people & body"), "People & Body");
        assert_eq!(capitalized("objets"), "Objets");
        assert_eq!(capitalized("über alles"), "Über Alles");
        assert_eq!(capitalized("人物与身体"), "人物与身体");
    }
}
