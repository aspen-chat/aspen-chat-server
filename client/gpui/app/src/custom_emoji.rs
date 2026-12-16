//! A community's own emoji drawn where a glyph would be (`CustomEmojiGlyph.tsx`): its picture in
//! a box the text's size grows, named for assistive technology and on hover by `:name:`. An id
//! the community's list does not hold (an emoji since removed, or another community's) is a
//! dashed placeholder; one whose picture is not here yet, or cannot be read, a plain box.
//!
//! In a message's text the glyph takes the room of a run of no-break spaces, laid out with the
//! words around it, and [`EmojiText`] draws each picture over its run; GPUI's text has no place
//! for an element among its words. Among words the picture grows by the scale emoji glyphs are
//! drawn at (`fonts::emoji_scale`), so the two stand the same size, rising from the text's foot
//! into the room above it without making its line any taller (`custom-emoji` in `styles.css`).

use crate::media;
use aspen_client_core::i18n::tr;
use aspen_client_core::safe_url::media_url;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, CustomEmojiId};
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use std::ops::Range;

/// The box an emoji among words takes before it grows by `fonts::emoji_scale`, in the text's ems
/// (`--custom-emoji-box`).
pub const TEXT_BOX: f32 = 1.375;
/// What stands for an emoji in a line's text: a space that keeps to the words beside it.
const ROOM: char = '\u{a0}';
/// A break opportunity of no width, set on each side of an emoji's room, so a line may break
/// before or after it as it would around a picture among words.
const MAY_BREAK: char = '\u{200b}';

/// What one emoji shows.
#[derive(Debug, Clone)]
pub enum Glyph {
    /// Not among the community's emoji.
    Unknown,
    /// Known, its picture not here: its record is on the way or gone.
    Blank {
        name: String,
    },
    Picture {
        name: String,
        src: String,
    },
}

impl Glyph {
    /// The emoji `id` names, as found among `community`'s; asks for its picture's record where
    /// the store lacks it.
    pub fn of(
        id: CustomEmojiId,
        community: Option<CommunityId>,
        store: &RecordStore,
        sync: &Sync,
        loopback: bool,
    ) -> Glyph {
        let Some(emoji) = store
            .custom_emoji_by_id(id)
            .filter(|emoji| Some(emoji.community) == community)
        else {
            return Glyph::Unknown;
        };
        let name = emoji.name.clone();
        let src = match store.icon(emoji.icon) {
            Some(icon) => media_url(&icon.download_url, loopback),
            None => {
                sync.ensure_icon(emoji.icon);
                None
            }
        };
        match src {
            Some(src) => Glyph::Picture { name, src },
            None => Glyph::Blank { name },
        }
    }

    /// What assistive technology reads it as.
    pub fn spoken(&self) -> String {
        match self {
            Glyph::Unknown => tr::emoji::unknown(),
            Glyph::Blank { name } | Glyph::Picture { name, .. } => format!(":{name}:"),
        }
    }

    /// The glyph filling the box it is given.
    pub fn draw(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let blank = || div().size_full().rounded_sm().bg(theme.muted);
        match self {
            Glyph::Unknown => div()
                .size_full()
                .rounded_sm()
                .border_1()
                .border_dashed()
                .border_color(theme.border)
                .into_any_element(),
            Glyph::Blank { .. } => blank().into_any_element(),
            Glyph::Picture { src, .. } => {
                let muted = theme.muted;
                media::filling(src.clone(), ObjectFit::Contain, move || {
                    div().size_full().rounded_sm().bg(muted).into_any_element()
                })
                .into_any_element()
            }
        }
    }
}

/// How many no-break spaces of the text's face make at least an emoji's box among words, grown by
/// `fonts::emoji_scale`, by the face's own widths, so the room scales with the text however large
/// it is set.
pub fn room_len(font: &Font, cx: &App) -> usize {
    let text_system = cx.text_system();
    let size = px(100.);
    let id = text_system.resolve_font(font);
    let space = text_system
        .advance(id, size, ROOM)
        .map(|advance| f32::from(advance.width) / f32::from(size))
        .ok()
        .filter(|ems| *ems > 0.05)
        // A typical space, where the face cannot say.
        .unwrap_or(0.25);
    (TEXT_BOX * crate::fonts::emoji_scale() / space).ceil() as usize
}

/// How far below a row's top its text's foot lies (CSS's text-bottom): the foot of the ascent and
/// descent of the fonts the row asks for, set in the middle of its height as GPUI sets its glyphs.
fn text_foot(line_height: Pixels, ascent: Pixels, descent: Pixels) -> Pixels {
    (line_height + ascent + descent) / 2.
}

/// Where an emoji's picture of `side` is drawn in its room, between `room`'s ends: centred in it
/// and no wider, its foot on the text's `foot` (`align-text-bottom`), so a picture taller than
/// the row rises into the room above it rather than reaching below the text.
fn picture(room: Range<Pixels>, foot: Pixels, side: Pixels) -> Bounds<Pixels> {
    let side = side.min(room.end - room.start);
    Bounds::new(
        point(
            room.start + (room.end - room.start - side) / 2.,
            foot - side,
        ),
        size(side, side),
    )
}

/// Writes an emoji's room into `written`, returning where the spaces lie.
pub fn write_room(written: &mut String, len: usize) -> Range<usize> {
    written.push(MAY_BREAK);
    let start = written.len();
    written.extend(std::iter::repeat_n(ROOM, len));
    let end = written.len();
    written.push(MAY_BREAK);
    start..end
}

/// A line of text with emoji drawn over the room kept for each, and keys over ranges of it that
/// the keyboard reaches (`with_keys`). Assistive technology reads the line with each emoji's
/// `:name:` where its room is.
pub struct EmojiText {
    id: ElementId,
    text: InteractiveText,
    layout: TextLayout,
    glyphs: Vec<(Range<usize>, AnyElement)>,
    /// Which of `glyphs` the last prepaint placed, which paint draws.
    placed: Vec<bool>,
    keys: Vec<(Range<usize>, Option<MakeKey>)>,
    /// The keys the last prepaint made and placed, which paint draws.
    made: Vec<AnyElement>,
    spoken: SharedString,
}

/// Makes a key of a line of text: an element that takes `FocusHandle`'s focus, drawn over the
/// range of the text it stands for, filling the space it is given.
pub type MakeKey = Box<dyn FnOnce(FocusHandle) -> AnyElement>;

impl EmojiText {
    /// `text`, whose layout is `layout`, with each of `glyphs` drawn over the byte range of its
    /// room.
    pub fn new(
        id: impl Into<ElementId>,
        layout: TextLayout,
        text: InteractiveText,
        glyphs: Vec<(Range<usize>, AnyElement)>,
        spoken: impl Into<SharedString>,
    ) -> EmojiText {
        EmojiText {
            id: id.into(),
            layout,
            text,
            placed: vec![false; glyphs.len()],
            glyphs,
            keys: Vec::new(),
            made: Vec::new(),
            spoken: spoken.into(),
        }
    }

    /// Draws each of `keys` over its range of the text, from its start to its end or, where the
    /// range wraps, to the end of its first line. Each key's focus handle is kept while the line
    /// is drawn, so a key focused stays focused from frame to frame.
    pub fn with_keys(mut self, keys: Vec<(Range<usize>, MakeKey)>) -> EmojiText {
        self.keys = keys
            .into_iter()
            .map(|(range, make)| (range, Some(make)))
            .collect();
        self
    }
}

impl Element for EmojiText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<accesskit::Role> {
        Some(accesskit::Role::Label)
    }

    // The text inside is laid out, drawn, and clicked through its own element's methods, called
    // here rather than as a child, so it is not heard a second time without the names.
    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        node.set_value(self.spoken.to_string());
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.text.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        let hitbox = self
            .text
            .prepaint(id, inspector_id, bounds, state, window, cx);
        let line_height = self.layout.line_height();
        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let side = font_size * TEXT_BOX * crate::fonts::emoji_scale();
        for ((room, glyph), placed) in self.glyphs.iter_mut().zip(&mut self.placed) {
            *placed = false;
            let (Some(start), Some(end), Some(line)) = (
                self.layout.position_for_index(room.start),
                self.layout.position_for_index(room.end),
                self.layout.line_layout_for_index(room.start),
            ) else {
                continue;
            };
            // A room is never broken across lines: its spaces keep together.
            if start.y != end.y || end.x <= start.x {
                continue;
            }
            let line = &line.unwrapped_layout;
            let picture = picture(
                start.x..end.x,
                start.y + text_foot(line_height, line.ascent, line.descent),
                side,
            );
            glyph.prepaint_as_root(
                picture.origin,
                picture.size.map(AvailableSpace::Definite),
                window,
                cx,
            );
            *placed = true;
        }
        if !self.keys.is_empty() {
            self.made.clear();
            let handles = window.with_optional_element_state(
                id,
                |handles: Option<Option<Vec<FocusHandle>>>, _| {
                    let mut handles = handles.flatten().unwrap_or_default();
                    handles.resize_with(self.keys.len(), || cx.focus_handle());
                    (handles.clone(), Some(handles))
                },
            );
            for ((room, make), focus) in self.keys.iter_mut().zip(handles) {
                let (Some(start), Some(end), Some(make)) = (
                    self.layout.position_for_index(room.start),
                    self.layout.position_for_index(room.end),
                    make.take(),
                ) else {
                    continue;
                };
                let right = if end.y == start.y {
                    end.x
                } else {
                    bounds.right()
                };
                if right <= start.x {
                    continue;
                }
                let mut key = make(focus);
                key.prepaint_as_root(
                    start,
                    size(right - start.x, line_height).map(AvailableSpace::Definite),
                    window,
                    cx,
                );
                self.made.push(key);
            }
        }
        hitbox
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text
            .paint(id, inspector_id, bounds, state, hitbox, window, cx);
        for ((_, glyph), placed) in self.glyphs.iter_mut().zip(&self.placed) {
            if *placed {
                glyph.paint(window, cx);
            }
        }
        for key in &mut self.made {
            key.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Grown by the emoji scale, the picture keeps its foot where the unscaled one stood and
    /// rises above the row, which keeps its height; a room too narrow narrows it.
    #[::core::prelude::v1::test]
    fn a_grown_picture_rises_from_the_texts_foot() {
        let (font_size, line_height) = (px(16.), px(22.));
        let foot = px(100.) + text_foot(line_height, px(15.), px(4.));
        assert_eq!(foot, px(120.5));
        let unscaled = picture(px(10.)..px(40.), foot, font_size * TEXT_BOX);
        let grown = picture(px(10.)..px(40.), foot, font_size * TEXT_BOX * 1.2);
        assert_eq!(unscaled.bottom(), foot);
        assert_eq!(grown.bottom(), foot);
        assert_eq!(unscaled.size.width, px(22.));
        assert!((f32::from(grown.size.width) - 26.4).abs() < 1e-4);
        assert!(grown.top() < unscaled.top());
        assert_eq!(grown.center().x, unscaled.center().x);
        let narrow = picture(px(10.)..px(20.), foot, font_size * TEXT_BOX * 1.2);
        assert_eq!(narrow.size, size(px(10.), px(10.)));
        assert_eq!(narrow.bottom(), foot);
    }
}
