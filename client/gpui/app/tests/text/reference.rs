//! What the text should be, from implementations that share no code with the GPUI client's text
//! path: HarfBuzz itself (`harfbuzz_rs_now`, building the release it bundles; see
//! `client/gpui/.cargo/config.toml`) for shaping, and ICU4X's data and segmenters for direction,
//! scripts, line breaks, and graphemes.

use crate::platform::FaceSource;
use harfbuzz_rs_now as hb;
use icu_properties::props::{BidiClass, DefaultIgnorableCodePoint, Script, WhiteSpace};
use icu_properties::{CodePointMapData, CodePointSetData, PropertyNamesShort};
use icu_segmenter::options::LineBreakOptions;
use icu_segmenter::{GraphemeClusterSegmenter, LineSegmenter};
use std::ops::Range;
use unicode_bidi::{BidiInfo, Level};

/// One glyph as HarfBuzz shapes it, in pixels at the size asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Glyph {
    pub id: u32,
    /// The byte in the text its cluster starts at.
    pub cluster: usize,
    /// Where it is drawn, from the pen's start: the pen's advance so far and its offset.
    pub x: f32,
    pub y: f32,
    pub advance: f32,
}

/// Shapes `text[range]`, with the rest of `text` as its context (Arabic joining, for one, reads
/// past an item's ends), in `face` at its drawn weight, in the direction `rtl` says and the
/// item's own script.
pub fn shape(
    face: &FaceSource,
    text: &str,
    range: Range<usize>,
    rtl: bool,
    font_size: f32,
) -> Vec<Glyph> {
    let data = (*face.data).as_ref();
    let hb_face = hb::Face::from_bytes(data, face.index);
    let upem = hb_face.upem() as f32;
    let mut font = hb::Font::new(hb_face);
    if face.has_weight_axis {
        font.set_variations(&[hb::Variation::new(b"wght", f32::from(face.weight))]);
    }
    let buffer = hb::UnicodeBuffer::new()
        .add_str_item(text, &text[range.clone()])
        .set_direction(if rtl {
            hb::Direction::Rtl
        } else {
            hb::Direction::Ltr
        });
    // The script of the run the item lies in (UAX #24), which for an item of digits or other
    // Common characters is the script of the text around it, not one HarfBuzz would guess from
    // the item alone: Hebrew's shaper, for one, applies no GPOS from a face without Hebrew in it.
    let buffer = match script_runs(text)
        .into_iter()
        .find(|(run, _)| run.contains(&range.start))
    {
        Some((_, script)) if script != "Zyyy" => {
            buffer.set_script(script.parse().expect("an ISO 15924 code is a tag"))
        }
        _ => buffer,
    }
    .guess_segment_properties();
    let output = hb::shape(&font, buffer, &[]);
    let scale = font_size / upem;
    let mut pen = 0.;
    output
        .get_glyph_infos()
        .iter()
        .zip(output.get_glyph_positions())
        .map(|(info, position)| {
            let glyph = Glyph {
                id: info.codepoint,
                cluster: info.cluster as usize,
                x: pen + position.x_offset as f32 * scale,
                y: -position.y_offset as f32 * scale,
                advance: position.x_advance as f32 * scale,
            };
            pen += glyph.advance;
            glyph
        })
        .collect()
}

/// The embedding level of each byte of `text`, a paragraph whose direction its first strong
/// letter decides (UAX #9, P2 and P3), resolved with ICU4X's bidi classes.
pub struct Bidi<'a> {
    info: BidiInfo<'a>,
}

impl<'a> Bidi<'a> {
    pub fn new(text: &'a str) -> Self {
        let classes = CodePointMapData::<BidiClass>::new();
        Self {
            info: BidiInfo::new_with_data_source(&classes, text, None),
        }
    }

    /// The resolved level of the byte at `index`, before a line's reordering.
    pub fn level(&self, index: usize) -> Level {
        self.info.levels[index]
    }

    /// The bytes of `line`, a range of whole characters, by where each character is drawn from
    /// left to right (UAX #9, L1 and L2): each character's first byte.
    pub fn visual_order(&self, line: Range<usize>) -> Vec<usize> {
        let paragraph = &self.info.paragraphs[0];
        // Levels for every byte of the text, those of `line` reordered as one line.
        let levels = self.info.reordered_levels(paragraph, line.clone());
        let starts: Vec<usize> = self.info.text[line.clone()]
            .char_indices()
            .map(|(index, _)| line.start + index)
            .collect();
        let line_levels: Vec<Level> = starts.iter().map(|&start| levels[start]).collect();
        BidiInfo::reorder_visual(&line_levels)
            .into_iter()
            .map(|char_index| starts[char_index])
            .collect()
    }
}

/// The text's runs of one script (UAX #24), each character of the Common or Inherited script
/// taking its neighbours', as a shaper itemizes them. Each run is its range and its ISO 15924
/// code.
pub fn script_runs(text: &str) -> Vec<(Range<usize>, String)> {
    let scripts = CodePointMapData::<Script>::new();
    let names = PropertyNamesShort::<Script>::new();
    let mut runs: Vec<(Range<usize>, Option<Script>)> = Vec::new();
    for (index, character) in text.char_indices() {
        let script = scripts.get(character);
        let script = (script != Script::Common && script != Script::Inherited).then_some(script);
        let end = index + character.len_utf8();
        match runs.last_mut() {
            Some((range, current)) if script.is_none() || *current == script => range.end = end,
            Some((range, current @ None)) => {
                range.end = end;
                *current = script;
            }
            _ => runs.push((index..end, script)),
        }
    }
    runs.into_iter()
        .map(|(range, script)| {
            let name = script
                .and_then(|script| names.get_locale_script(script))
                .map_or_else(|| "Zyyy".to_owned(), |script| script.as_str().to_owned());
            (range, name)
        })
        .collect()
}

/// Where a line may break as Chromium breaks it: where UAX #14 allows, with dictionaries for the
/// scripts that set no spaces between words (Thai, Lao, Khmer, Myanmar), as ICU breaks them, but
/// after a slash only before what is not a letter or a mark of ASCII, as Chromium's own table of
/// ASCII pairs has it, so an address is not broken at its slashes. Each is the byte a line may
/// start at, without the text's start and end.
pub fn line_breaks(text: &str) -> Vec<usize> {
    LineSegmenter::new_dictionary(LineBreakOptions::default())
        .segment_str(text)
        .filter(|&index| index != 0 && index != text.len())
        .filter(|&index| {
            let slash_before = text.as_bytes()[index - 1] == b'/';
            let ascii_after = text.as_bytes()[index].is_ascii_graphic();
            !(slash_before && ascii_after)
        })
        .collect()
}

/// The text's extended grapheme clusters (UAX #29), as the bytes each starts at.
pub fn grapheme_starts(text: &str) -> Vec<usize> {
    GraphemeClusterSegmenter::new()
        .segment_str(text)
        .filter(|&index| index != text.len())
        .collect()
}

/// Whether `text` draws no ink in any face: only white space and default-ignorable characters,
/// which HarfBuzz draws with the face's space glyph (UAX #44's `White_Space` and
/// `Default_Ignorable_Code_Point`), but for the Ogham space mark, which Ogham draws as a stroke
/// along its stem line.
pub fn is_inkless(text: &str) -> bool {
    let white = CodePointSetData::new::<WhiteSpace>();
    let ignorable = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    text.chars().all(|character| {
        character != '\u{1680}' && (white.contains(character) || ignorable.contains(character))
    })
}
