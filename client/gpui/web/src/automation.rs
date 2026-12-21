//! What the web build's driver (`drive/`) asks the app and a person does not. Everything else the
//! driver does as a person would, through the page's pointer and keys.

use gpui_kit::*;
use std::cell::RefCell;
use unicode_segmentation::UnicodeSegmentation as _;
use wasm_bindgen::prelude::*;

thread_local! {
    static WINDOW: RefCell<Option<(AnyWindowHandle, AsyncApp)>> = const { RefCell::new(None) };
}

/// Lets the driver ask `window`.
pub fn attach(window: &mut Window, cx: &mut App) {
    WINDOW.set(Some((window.window_handle(), cx.to_async())));
}

/// The accessibility tree of the last frame drawn, as GPUI's debug JSON: each node's role, name,
/// states, and bounds in physical pixels. `undefined` before the first frame.
#[wasm_bindgen]
pub fn accessibility_tree() -> Option<String> {
    let (window, mut cx) = WINDOW.with_borrow(Clone::clone)?;
    window
        .update(&mut cx, |_, window, _| window.debug_a11y_tree_json())
        .ok()
        .flatten()
}

/// Where the control a press reaches is drawn, for each of `points`, two numbers each (across and
/// down, in the app's own pixels): its left, top, right, and bottom in those pixels, all NaN where
/// a press reaches none.
#[wasm_bindgen]
pub fn controls_at(points: &[f32]) -> Option<Vec<f32>> {
    let (window, mut cx) = WINDOW.with_borrow(Clone::clone)?;
    window
        .update(&mut cx, |_, window, _| {
            points
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|&[across, down]| {
                    window
                        .control_at(point(px(across), px(down)))
                        .map_or([f32::NAN; 4], |drawn| {
                            [drawn.left(), drawn.top(), drawn.right(), drawn.bottom()]
                                .map(f32::from)
                        })
                })
                .collect()
        })
        .ok()
}

/// Fails as a defect in the app would, while it is drawing.
#[wasm_bindgen]
pub fn panic_in_drawing() {
    let Some((window, mut cx)) = WINDOW.with_borrow(Clone::clone) else {
        return;
    };
    let _ = window.update(&mut cx, |_, _, _| panic!("the driver asked for a panic"));
}

/// How `text` is drawn as a message's words are, as JSON: `missing`, what no face draws; `browser`,
/// what the browser's own fonts stand in for; and `waiting`, how many font files are on their way,
/// until which neither is settled. Asking fetches the faces it needs.
#[wasm_bindgen]
pub fn text_drawn(text: &str) -> Option<String> {
    let (window, mut cx) = WINDOW.with_borrow(Clone::clone)?;
    window
        .update(&mut cx, |_, window, cx| {
            let run = TextRun {
                len: text.len(),
                font: aspen_gpui::fonts::text(cx),
                ..Default::default()
            };
            let line = window
                .text_system()
                .layout_line(text, px(16.), &[run], None);
            let drawn = |wanted: fn(FontId, GlyphId) -> bool| -> Vec<&str> {
                line.runs
                    .iter()
                    .flat_map(|run| run.glyphs.iter().map(|glyph| (run.font_id, glyph)))
                    .filter(|(font, glyph)| wanted(*font, glyph.id))
                    .filter_map(|(_, glyph)| {
                        text.grapheme_indices(true)
                            .find(|(at, grapheme)| {
                                (*at..at + grapheme.len()).contains(&glyph.index)
                            })
                            .map(|(_, grapheme)| grapheme)
                    })
                    .collect()
            };
            serde_json::json!({
                "missing": drawn(|font, glyph| glyph.0 == 0 && !by_canvas(font)),
                "browser": drawn(|font, _| by_canvas(font)),
                "waiting": aspen_gpui::fonts::web::on_their_way(),
            })
            .to_string()
        })
        .ok()
}

/// Whether `font` is one of the browser's, which the web platform's text system numbers from the
/// highest bit up (`CANVAS_FONT_BIT`).
fn by_canvas(font: FontId) -> bool {
    font.0 >> (usize::BITS - 1) == 1
}
