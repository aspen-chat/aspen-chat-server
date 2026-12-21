//! Draws each case of `spec/text/corpus.json` in GPUI's offscreen renderer and compares it with
//! Chromium's picture of the same text in the same faces, plain and with a third of it selected.
//! `client/gpui/scripts/text_pixels.mjs` runs both halves:
//!
//! - `text_pixels plan <directory>` prints, as JSON, what both draw: each case, its direction, the
//!   range selected, and the faces GPUI draws it in, so Chromium is given those faces and no
//!   others. A face GPUI holds only in memory is written into `<directory>` for Chromium to load.
//!   It names too the TypeScript client's own stylesheets and font stack, for a third picture of
//!   each case: Chromium choosing the faces as the TypeScript client has it choose them, from
//!   the same Fontsource slices by `unicode-range`.
//! - `text_pixels compare <directory>` draws GPUI's pictures beside the `<case>.chromium.png`,
//!   `<case>.selected.chromium.png`, and `<case>.typescript.chromium.png` the script saved there,
//!   scores each pair, writes a `.diff.png` for each pair over [`THRESHOLD`], and exits 1 if any
//!   is that [`KNOWN`] does not list, or one it lists is not.
//!
//! Each case is drawn again in a family the reader chose (`<case>.chosen`), Intel One Mono
//! registered as the font library registers one ([`CHOSEN_FACES`]), plain and selected: the
//! chosen family draws what it holds and Aspen's bundled faces the rest, and a selection over
//! them covers what it selects. The TypeScript client's picture is of its own stack alone.
//!
//! The score is perceptual rather than exact, since the two rasterize the same outlines with
//! different antialiasing: each picture becomes how far each pixel is from the paper, blurred by
//! [`BLUR_SIGMA`], and the score is the share of that ink the two do not hold in common. A glyph
//! a pixel off scores little; a missing, doubled, or misplaced glyph, a wrong face, or a selection
//! over the wrong graphemes scores far more.

use aspen_gpui::fonts;
use aspen_gpui::theme::{self, ActiveTokens};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_renderer_wgpu::{CosmicTextSystem, FaceSource};
use image::{Rgba as Pixel, RgbaImage};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// The picture's size in points, a message column's width; both draw it at GPUI's headless
/// window's scale factor, which the plan names.
const WIDTH: u32 = 480;
const HEIGHT: u32 = 160;
/// The padding around the text, in pixels.
const PADDING: f32 = 8.;
/// The TypeScript client's message text: 16px on 24px lines.
const FONT_SIZE: f32 = 16.;
const LINE_HEIGHT: f32 = 24.;
/// The standard deviation of the blur each picture is compared after, in points: enough to make
/// a stroke drawn half a pixel over by another rasterizer the same stroke.
const BLUR_SIGMA: f32 = 1.5;
/// The highest score a pair may have. Pairs whose every glyph GPUI places where Chromium does,
/// to a hundredth of a pixel, score up to about 0.1, from how the two rasterize the same outlines;
/// a face, glyph, presentation, baseline, line break, or selection that differs from Chromium's
/// scored from 0.16 to 0.69. A glyph a point out of place scores
/// little more than one in place: where glyphs sit is `tests/text`'s HarfBuzz check's to hold.
const THRESHOLD: f32 = 0.15;
/// The pairs known to differ, each with why GPUI is left drawing it as it does. The comparison
/// fails on a pair listed here that no longer differs, so the list stays true.
const KNOWN: [(&str, &str); 11] = [
    ("long-url", BREAKS_AFTER_SLASH),
    ("long-url.selected", BREAKS_AFTER_SLASH),
    ("long-url.chosen", BREAKS_AFTER_SLASH),
    ("long-url.chosen.selected", BREAKS_AFTER_SLASH),
    ("long-url.typescript", BREAKS_AFTER_SLASH),
    ("latin-stacked-marks.typescript", MARKS_FROM_THE_SYSTEM),
    ("mongolian-suffix", SUFFIX_APART),
    ("mongolian-suffix.selected", SUFFIX_APART),
    ("mongolian-suffix.chosen", SUFFIX_APART),
    ("mongolian-suffix.chosen.selected", SUFFIX_APART),
    ("mongolian-suffix.typescript", SUFFIX_APART),
];
/// GPUI breaks the URL after a slash before a letter, where UAX #14 allows a break and the
/// wrapping check in `tests/text`, against ICU4X, holds that it does; Chromium allows none there,
/// so it breaks inside a word instead (`overflow-wrap: anywhere`).
const BREAKS_AFTER_SLASH: &str = "Chromium breaks no line after a slash before a letter";
/// Fontsource's slices of Inclusive Sans and Noto Sans hold no combining circumflex, breve, or
/// overlay (U+0302, U+0306, U+0335 to U+0338), so Chromium given the TypeScript client's
/// stylesheets draws those marks from the system's Noto Sans. GPUI draws Inclusive Sans whole,
/// which has them but anchors none to q or x (`tests/text`'s known `latin-stacked-marks`).
const MARKS_FROM_THE_SYSTEM: &str =
    "the TypeScript client draws marks its faces' slices leave out from the system's faces";
/// Chromium draws a narrow no-break space in the first face of the stack (Inclusive Sans, or the
/// family the reader chose), from its own space, which splits a Mongolian word's run there, so the
/// suffix after it is shaped as a word of its own and its first letter takes the form that begins
/// a word. GPUI keeps the space in Noto Sans Mongolian and shapes the suffix with its word, as
/// `tests/text`'s `a_mongolian_suffix_is_shaped_with_its_word` holds.
const SUFFIX_APART: &str = "Chromium shapes a Mongolian suffix apart from its word";
/// The language the pictures are drawn for, which chooses the regional CJK face.
const LOCALE: &str = "en";
/// The faces of the family the `.chosen` cases are drawn in (Intel One Mono, OFL), which holds
/// Latin, Greek, and Cyrillic and no other script.
const CHOSEN_FACES: [&[u8]; 2] = [
    include_bytes!("../../fonts/intelonemono/IntelOneMono[wght].ttf"),
    include_bytes!("../../fonts/intelonemono/IntelOneMono-Italic[wght].ttf"),
];

#[derive(Deserialize)]
struct Corpus {
    cases: Vec<CorpusCase>,
}

#[derive(Deserialize)]
struct CorpusCase {
    id: String,
    text: String,
}

/// What both draw, as `text_pixels.mjs` reads it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    width: u32,
    height: u32,
    scale: f32,
    padding: f32,
    font_size: f32,
    line_height: f32,
    ink: String,
    paper: String,
    /// What selected text is drawn on, and in.
    selection: String,
    selection_ink: String,
    typescript: TypeScriptPage,
    cases: Vec<PlannedCase>,
}

/// How the TypeScript client sets a message's text: the stylesheets that declare its faces and
/// stacks, as file URLs in the order its page loads them, and the `font-family` its messages
/// take, for a page in [`LOCALE`].
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TypeScriptPage {
    stylesheets: Vec<String>,
    font_family: String,
    lang: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PlannedCase {
    id: String,
    text: String,
    /// Drawn in the chosen family, of which the TypeScript client's own picture says nothing.
    chosen: bool,
    right_to_left: bool,
    /// The range selected, in UTF-16 code units, as a DOM range counts.
    selected: [usize; 2],
    /// The faces GPUI draws the case in, in the order Chromium is to try them: the chain
    /// `aspen_gpui::fonts` names, then the faces the system's fallback chose.
    faces: Vec<PlannedFace>,
}

/// A face as CSS's `src` names it: a file, or a system face by its PostScript name where the
/// face is one of a collection, which a URL cannot pick out.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PlannedFace {
    family: String,
    src: String,
    /// How much larger than the text around it the face is drawn, as CSS's `size-adjust`
    /// (`LazyFont::size_adjust`).
    size_adjust: f32,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().expect("plan or compare");
    let directory = PathBuf::from(args.next().expect("the directory the pictures are in"));
    std::fs::create_dir_all(&directory).unwrap();
    match mode.as_str() {
        "plan" => plan(&directory),
        "compare" => {
            if !compare(&directory) {
                std::process::exit(1);
            }
        }
        other => panic!("{other:?} is neither plan nor compare"),
    }
}

fn cases() -> Vec<CorpusCase> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../spec/text/corpus.json");
    let corpus: Corpus = serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    corpus.cases
}

/// The alias the chosen family is drawn under, the first the font library gives.
fn chosen_alias() -> String {
    aspen_client_core::font_library::alias(1)
}

/// A case's id, and whether it is drawn in the chosen family: each case plain, then each again
/// chosen.
fn variants() -> Vec<(CorpusCase, bool)> {
    let cases = cases();
    let chosen: Vec<(CorpusCase, bool)> = cases
        .iter()
        .map(|case| {
            let id = format!("{}.chosen", case.id);
            let text = case.text.clone();
            (CorpusCase { id, text }, true)
        })
        .collect();
    cases
        .into_iter()
        .map(|case| (case, false))
        .chain(chosen)
        .collect()
}

/// The font a case is drawn in.
fn case_font(chosen: bool) -> Font {
    let alias = chosen.then(chosen_alias);
    fonts::font_for(fonts::FontRole::Text, alias.as_deref(), LOCALE)
}

/// A headless app drawing as the client does, with the chosen family registered, and its text
/// system, whose faces the plan names.
fn app() -> (HeadlessAppContext, Arc<CosmicTextSystem>) {
    let platform = Arc::new(CosmicTextSystem::new("Noto Sans"));
    let mut cx = HeadlessAppContext::with_platform(
        platform.clone(),
        Arc::new(aspen_gpui::icons::Assets),
        || {
            gpui_kit::platform::current_headless_renderer()
                .map(|renderer| renderer.map(|renderer| renderer as _))
        },
    );
    cx.update(|cx| {
        gpui_kit::init(cx);
        fonts::install(cx).unwrap();
        theme::apply(theme::Choices::default(), WindowAppearance::Light, cx);
        let faces = CHOSEN_FACES.iter().map(|face| face.to_vec()).collect();
        assert_eq!(cx.text_system().add_fonts_as(&chosen_alias(), faces), 2);
    });
    (cx, platform)
}

/// The range of `text` selected: from the grapheme boundary nearest a third of the way in to the
/// one nearest two thirds, at least one grapheme.
fn selected(text: &str) -> Range<usize> {
    let boundaries: Vec<usize> = icu_segmenter::GraphemeClusterSegmenter::new()
        .segment_str(text)
        .collect();
    let nearest = |to: usize| {
        *boundaries
            .iter()
            .min_by_key(|&&boundary| boundary.abs_diff(to))
            .unwrap()
    };
    let start = nearest(text.len() / 3);
    let end = nearest(text.len() * 2 / 3);
    let end = if end > start {
        end
    } else {
        boundaries
            .iter()
            .copied()
            .find(|&boundary| boundary > start)
            .unwrap_or(text.len())
    };
    start..end
}

/// The graphemes of `text` within `range`.
fn graphemes(text: &str, range: Range<usize>) -> impl Iterator<Item = Range<usize>> {
    let boundaries: Vec<usize> = icu_segmenter::GraphemeClusterSegmenter::new()
        .segment_str(text)
        .collect();
    let starts = boundaries.clone();
    starts
        .into_iter()
        .zip(boundaries.into_iter().skip(1))
        .map(|(start, end)| start..end)
        .filter(move |grapheme| range.start <= grapheme.start && grapheme.end <= range.end)
}

fn utf16(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

fn hex(color: Rgba) -> String {
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(color.r),
        channel(color.g),
        channel(color.b)
    )
}

/// The faces GPUI draws `text` in, as [`PlannedCase::faces`] orders them.
fn faces_of(
    cx: &mut HeadlessAppContext,
    platform: &CosmicTextSystem,
    text: &str,
    chosen: bool,
    directory: &Path,
) -> Vec<PlannedFace> {
    let runs = [TextRun {
        len: text.len(),
        font: case_font(chosen),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    let layout = cx.update(|cx| {
        WindowTextSystem::new(cx.text_system().clone()).layout_line(
            text,
            px(FONT_SIZE),
            &runs,
            None,
        )
    });
    let chain: Vec<String> = chosen
        .then(chosen_alias)
        .into_iter()
        .chain(std::iter::once(fonts::TEXT_FAMILY.to_owned()))
        .chain(fonts::before_han())
        .chain(
            fonts::han_order(LOCALE)
                .into_iter()
                .map(|han| han.family().to_owned()),
        )
        .collect();
    // The face asked for comes first though the text draws nothing in it, since it places the
    // baseline, in GPUI as the first available font does in CSS.
    let asked = cx.update(|cx| cx.text_system().resolve_font(&runs[0].font));
    // Each face by where it ranks: its family's place in the chain, or after the chain, and then
    // the order the text first uses it, which orders the slices of one family.
    let mut ranked: BTreeMap<(usize, usize), FaceSource> = BTreeMap::new();
    let mut seen = Vec::new();
    let used = std::iter::once(asked).chain(layout.runs.iter().map(|run| run.font_id));
    for (order, font_id) in used.enumerate() {
        let face = platform
            .face_source(font_id)
            .expect("the text system made the font");
        // A face read from memory is told apart by its bytes, since each slice of a bundled
        // family is a face of its own under the family's one name.
        let bytes = Arc::as_ptr(&face.data).cast::<u8>() as usize;
        let key = (face.path.clone(), face.index, face.family.clone(), bytes);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let rank = chain
            .iter()
            .position(|family| *family == face.family)
            .map_or((chain.len(), order), |at| (at, order));
        ranked.insert(rank, face);
    }
    ranked
        .into_values()
        .enumerate()
        .map(|(at, face)| PlannedFace {
            family: format!("aspen-face-{at}"),
            src: css_source(&face, directory),
            size_adjust: fonts::bundled_faces()
                .iter()
                .find(|bundled| bundled.family == face.family)
                .map_or(1., |bundled| bundled.size_adjust),
        })
        .collect()
}

fn css_source(face: &FaceSource, directory: &Path) -> String {
    let data: &[u8] = (*face.data).as_ref();
    if data.starts_with(b"ttcf") {
        let parsed = ttf_parser::Face::parse(data, face.index).unwrap();
        let name = parsed
            .names()
            .into_iter()
            .find(|name| name.name_id == ttf_parser::name_id::POST_SCRIPT_NAME && name.is_unicode())
            .and_then(|name| name.to_string())
            .expect("a face in a collection has a PostScript name");
        return format!("local(\"{name}\")");
    }
    let path = match &face.path {
        Some(path) => path.clone(),
        None => {
            // Named by its contents too, since each slice of a family is a face of its own and
            // every case's faces are written before Chromium reads any.
            let mut hasher = std::hash::DefaultHasher::new();
            std::hash::Hash::hash(data, &mut hasher);
            let path = directory.join(format!(
                "{}-{:016x}.ttf",
                face.family.replace(' ', "-"),
                std::hash::Hasher::finish(&hasher)
            ));
            std::fs::write(&path, data).unwrap();
            path
        }
    };
    format!("url(\"file://{}\")", path.display())
}

fn plan(directory: &Path) {
    let (mut cx, platform) = app();
    let tokens = cx.update(|cx| cx.tokens());
    let scale = {
        let window: AnyWindowHandle = cx
            .open_window(size(px(WIDTH as f32), px(HEIGHT as f32)), |_, cx| {
                cx.new(|_| Picture {
                    text: SharedString::default(),
                    chosen: false,
                    right_to_left: false,
                    selected: None,
                    colours: None,
                    paper: None,
                    only: None,
                    drawn: Rc::default(),
                })
            })
            .unwrap()
            .into();
        cx.update_window(window, |_, window, _| {
            let scale = window.scale_factor();
            window.remove_window();
            scale
        })
        .unwrap()
    };
    let cases = variants()
        .into_iter()
        .map(|(case, chosen)| {
            let range = selected(&case.text);
            PlannedCase {
                faces: faces_of(&mut cx, &platform, &case.text, chosen, directory),
                chosen,
                right_to_left: aspen_client_core::i18n::reads_right_to_left(&case.text),
                selected: [utf16(&case.text, range.start), utf16(&case.text, range.end)],
                id: case.id,
                text: case.text,
            }
        })
        .collect();
    let plan = Plan {
        width: WIDTH,
        height: HEIGHT,
        scale,
        padding: PADDING,
        font_size: FONT_SIZE,
        line_height: LINE_HEIGHT,
        ink: hex(tokens.ink),
        paper: hex(tokens.surface),
        selection: hex(theme::selection(tokens).ground),
        selection_ink: hex(theme::selection(tokens).ink),
        typescript: typescript_page(),
        cases,
    };
    println!("{}", serde_json::to_string_pretty(&plan).unwrap());
}

/// The TypeScript client's stylesheets and message font, read from its sources: `faces.css`'s
/// imports, resolved as its bundler resolves a package's, then the two `fallbackFonts.ts` writes
/// (`text_pixels.mjs` has it write them first), and `styles.css`'s `--font-sans`.
fn typescript_page() -> TypeScriptPage {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/app");
    let read = |path: &Path| {
        std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    };
    let url = |path: PathBuf| {
        let path = path
            .canonicalize()
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        format!("file://{}", path.display())
    };
    let stylesheets = css::imports(&read(&app.join("src/faces.css")))
        .into_iter()
        .map(|import| url(app.join("node_modules").join(import)))
        .chain(
            ["fontStacks.css", "fontFaces.css"]
                .map(|name| url(app.join("src/generated").join(name))),
        )
        .collect();
    let font_family = css::custom_property(&read(&app.join("src/styles.css")), "--font-sans")
        .expect("styles.css sets --font-sans");
    TypeScriptPage {
        stylesheets,
        font_family,
        lang: LOCALE,
    }
}

/// What the comparison reads of the TypeScript client's stylesheets, with a CSS tokenizer.
mod css {
    use cssparser::{Delimiter, Parser, ParserInput, Token};

    /// The stylesheets a stylesheet's `@import` rules name, in order.
    pub fn imports(css: &str) -> Vec<String> {
        let mut input = ParserInput::new(css);
        let mut parser = Parser::new(&mut input);
        let mut imports = Vec::new();
        while let Ok(token) = parser.next() {
            if matches!(token, Token::AtKeyword(name) if name.eq_ignore_ascii_case("import")) {
                match parser.next() {
                    Ok(Token::QuotedString(name) | Token::UnquotedUrl(name)) => {
                        imports.push(name.to_string())
                    }
                    other => panic!("an @import names no stylesheet: {other:?}"),
                }
            }
        }
        imports
    }

    /// The value a declaration of the custom property `name` gives it, in any block, as written.
    pub fn custom_property(css: &str, name: &str) -> Option<String> {
        let mut input = ParserInput::new(css);
        find(&mut Parser::new(&mut input), name)
    }

    fn find(parser: &mut Parser, name: &str) -> Option<String> {
        while let Ok(token) = parser.next_including_whitespace_and_comments() {
            match token {
                Token::CurlyBracketBlock => {
                    // A nested block is read to its end, or the parser takes it for an error.
                    let found = parser
                        .parse_nested_block(|block| {
                            let found = find(block, name);
                            while block.next_including_whitespace_and_comments().is_ok() {}
                            Ok::<_, cssparser::ParseError<()>>(found)
                        })
                        .ok()
                        .flatten();
                    if found.is_some() {
                        return found;
                    }
                }
                Token::Ident(ident) if **ident == *name => {
                    parser.skip_whitespace();
                    if parser.expect_colon().is_err() {
                        continue;
                    }
                    let start = parser.position();
                    let _ = parser.parse_until_before(Delimiter::Semicolon, |value| {
                        while value.next().is_ok() {}
                        Ok::<_, cssparser::ParseError<()>>(())
                    });
                    return Some(parser.slice_from(start).trim().to_owned());
                }
                _ => {}
            }
        }
        None
    }
}

/// One case drawn as a message's text is: in the text face with the chain behind it, aligned to
/// the right where it reads right to left, and its selection drawn by its layout
/// ([`TextLayout::set_selected`]), as a selectable line has it drawn.
struct Picture {
    text: SharedString,
    chosen: bool,
    right_to_left: bool,
    selected: Option<Range<usize>>,
    /// The selection drawn in these colours, ground and ink, rather than the theme's.
    colours: Option<theme::Selection>,
    /// The picture drawn on this rather than the theme's surface.
    paper: Option<Rgba>,
    /// Only these bytes of the text drawn, in this colour, the rest laid out alike but not seen.
    only: Option<(Range<usize>, Rgba)>,
    /// Where the selection was drawn, in the picture's pixels, once it is drawn.
    drawn: Rc<RefCell<Drawn>>,
}

/// Where a picture's selection was drawn, in its pixels.
#[derive(Default)]
struct Drawn {
    /// The selection's ground: a box over each row's run of selected clusters.
    grounds: Vec<Rect>,
    /// Each selected grapheme's own box, as its layout places it.
    graphemes: Vec<Rect>,
}

/// A box in a picture's pixels: left, top, right, bottom.
type Rect = [f32; 4];

fn rect(bounds: Bounds<Pixels>, scale: f32) -> Rect {
    [
        f32::from(bounds.left()) * scale,
        f32::from(bounds.top()) * scale,
        f32::from(bounds.right()) * scale,
        f32::from(bounds.bottom()) * scale,
    ]
}

impl Render for Picture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let styled = match &self.only {
            // A colour is no shaping boundary, so what is drawn is laid out as the whole is.
            Some((only, colour)) => StyledText::new(self.text.clone()).with_highlights([(
                only.clone(),
                HighlightStyle {
                    color: Some((*colour).into()),
                    ..HighlightStyle::default()
                },
            )]),
            None => StyledText::new(self.text.clone()),
        };
        let layout = styled.layout().clone();
        let selected = self.selected.clone();
        let theme::Selection { ground, ink } =
            self.colours.unwrap_or_else(|| theme::selection(tokens));
        let (text, drawn) = (self.text.clone(), self.drawn.clone());
        div()
            .size_full()
            .bg(self.paper.unwrap_or(tokens.surface.into()))
            .p(px(PADDING))
            .font(case_font(self.chosen))
            .text_size(px(FONT_SIZE))
            .line_height(px(LINE_HEIGHT))
            .text_color(match self.only {
                Some(_) => transparent_black(),
                None => tokens.ink.into(),
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .when(self.right_to_left, |line| line.text_right())
                    .child(
                        // Painted before the text, once the text is laid out.
                        canvas(
                            |_, _, _| (),
                            move |_, (), window, _| {
                                let scale = window.scale_factor();
                                if let Some(range) = &selected {
                                    *drawn.borrow_mut() = Drawn {
                                        grounds: layout
                                            .selection_bounds(range.clone(), window)
                                            .into_iter()
                                            .map(|bounds| rect(bounds, scale))
                                            .collect(),
                                        graphemes: graphemes(&text, range.clone())
                                            .flat_map(|grapheme| {
                                                layout.selection_bounds(grapheme, window)
                                            })
                                            .map(|bounds| rect(bounds, scale))
                                            .collect(),
                                    };
                                }
                                layout.set_selected(selected.map(|range| SelectedText {
                                    ranges: vec![range],
                                    ground: ground.into(),
                                    ink: ink.into(),
                                }))
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(styled),
            )
    }
}

fn draw(cx: &mut HeadlessAppContext, picture: Picture) -> RgbaImage {
    let window: AnyWindowHandle = cx
        .open_window(size(px(WIDTH as f32), px(HEIGHT as f32)), move |_, cx| {
            cx.new(|_| picture)
        })
        .unwrap()
        .into();
    cx.update_window(window, |_, window, cx| {
        let _ = window.draw(cx);
    })
    .unwrap();
    let image = cx.capture_screenshot(window).unwrap();
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
    image
}

/// How far each pixel is from the paper, 0 to 1, blurred by [`BLUR_SIGMA`] points of `scale`
/// pixels.
fn ink(image: &RgbaImage, paper: Rgba, scale: f32) -> Vec<f32> {
    let sigma = BLUR_SIGMA * scale;
    let (width, height) = (image.width() as usize, image.height() as usize);
    let paper = [paper.r, paper.g, paper.b];
    let mut ink: Vec<f32> = image
        .pixels()
        .map(|pixel| {
            let squared: f32 = (0..3)
                .map(|channel| (f32::from(pixel[channel]) / 255. - paper[channel]).powi(2))
                .sum();
            (squared / 3.).sqrt()
        })
        .collect();
    let radius = (sigma * 3.).ceil() as isize;
    let kernel: Vec<f32> = (-radius..=radius)
        .map(|offset| (-(offset * offset) as f32 / (2. * sigma * sigma)).exp())
        .collect();
    let total: f32 = kernel.iter().sum();
    let blur = |ink: &[f32], step: (usize, usize)| -> Vec<f32> {
        let mut out = vec![0.; ink.len()];
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.;
                for (at, weight) in kernel.iter().enumerate() {
                    let offset = at as isize - radius;
                    let (sx, sy) = (
                        x as isize + offset * step.0 as isize,
                        y as isize + offset * step.1 as isize,
                    );
                    let sx = sx.clamp(0, width as isize - 1) as usize;
                    let sy = sy.clamp(0, height as isize - 1) as usize;
                    sum += weight * ink[sy * width + sx];
                }
                out[y * width + x] = sum / total;
            }
        }
        out
    };
    ink = blur(&ink, (1, 0));
    blur(&ink, (0, 1))
}

/// How far the whole picture may sit from Chromium's and still be the same, in points: Blink
/// rounds a face's ascent and descent to whole pixels where it places the baseline, so a line can
/// sit up to half a point from where GPUI, which keeps them exact, sets it.
const SHIFT: f32 = 1.;

/// The share of the two pictures' ink they do not hold in common, at the shift of GPUI's picture
/// within [`SHIFT`] that leaves least apart: 0 for the same picture, 1 for two with no ink in
/// the same place. Ink shifted past the picture's edge counts as apart.
fn score(chromium: &[f32], gpui: &[f32], width: usize, scale: f32) -> f32 {
    let height = chromium.len() / width;
    let reach = (SHIFT * scale).round() as isize;
    let at = |x: isize, y: isize| {
        if (0..width as isize).contains(&x) && (0..height as isize).contains(&y) {
            gpui[y as usize * width + x as usize]
        } else {
            0.
        }
    };
    let shifted = |dx: isize, dy: isize| {
        let (mut apart, mut either) = (0., 0.);
        for y in 0..height as isize {
            for x in 0..width as isize {
                let a = chromium[y as usize * width + x as usize];
                let b = at(x + dx, y + dy);
                apart += (a - b).abs();
                either += a.max(b);
            }
        }
        if either == 0. { 0. } else { apart / either }
    };
    (-reach..=reach)
        .flat_map(|dx| (-reach..=reach).map(move |dy| (dx, dy)))
        .map(|(dx, dy)| shifted(dx, dy))
        .fold(f32::INFINITY, f32::min)
}

/// The colours a selected picture is drawn in, as linear 0 to 1 channels of sRGB.
struct Colours {
    paper: [f32; 3],
    ink: [f32; 3],
    ground: [f32; 3],
    selected: [f32; 3],
}

fn channels(color: Rgba) -> [f32; 3] {
    [color.r, color.g, color.b]
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// How far `pixel` lies from the segment `from` to `to`, and where along it (0 to 1) it is
/// nearest.
fn along(pixel: [f32; 3], from: [f32; 3], to: [f32; 3]) -> (f32, f32) {
    let span: [f32; 3] = std::array::from_fn(|i| to[i] - from[i]);
    let length = span.iter().map(|c| c * c).sum::<f32>();
    let t = if length == 0. {
        0.
    } else {
        ((0..3).map(|i| (pixel[i] - from[i]) * span[i]).sum::<f32>() / length).clamp(0., 1.)
    };
    let off = (0..3)
        .map(|i| (pixel[i] - (from[i] + t * span[i])).powi(2))
        .sum::<f32>()
        .sqrt();
    (off, t)
}

/// How far a pixel may lie from a blend of two of a picture's colours and be taken for one.
const BLEND_TOLERANCE: f32 = 0.08;

/// How far a pixel may lie from the paper and be taken for it, where it could also be the
/// selection's ink, which may be nearly as light (white on an accent, over a paper a shade off
/// white): the ink's own pixels, where a glyph covers them whole, are the ink exactly.
const PAPER_TOLERANCE: f32 = 0.012;

/// How far, in logical pixels, a ground as drawn may reach above or below the box its layout
/// reports for it: Chromium's highlight is taller than the client rect of its text by about a
/// pixel and a half either way.
const GROUND_REACH: f32 = 2.;

/// The pixels, `[left, top, right, bottom]` inclusive, of the ground as drawn about `reported`, a
/// box its layout reports in `image`'s pixels: the box of what is drawn in the ground's own colour
/// and joined to what is within `reach` pixels of the box, along the rows it reaches. A ground's
/// edge is antialiased where it falls between pixels, and Chromium's runs on past the last
/// selected character of a line the selection goes on from, over the end of the line, where no
/// client rect says so, so what is wholly ground is found rather than taken from the box. Kept to
/// the box's rows, it is not joined to the ground of the line above or below.
fn drawn_ground(
    image: &RgbaImage,
    reported: Rect,
    ground: [f32; 3],
    reach: f32,
) -> Option<[u32; 4]> {
    let [left, top, right, bottom] = reported;
    let clamp = |value: f32, most: u32| (value.max(0.) as u32).min(most);
    let (width, height) = (image.width(), image.height());
    let (x0, x1) = (
        clamp(left - reach, width - 1),
        clamp(right + reach, width - 1),
    );
    let (y0, y1) = (
        clamp(top - reach, height - 1),
        clamp(bottom + reach, height - 1),
    );
    let is_ground = |x: u32, y: u32| {
        let pixel = image.get_pixel(x, y);
        let colour: [f32; 3] = std::array::from_fn(|i| f32::from(pixel[i]) / 255.);
        distance(colour, ground) < PAPER_TOLERANCE * 2.
    };
    let rows = (y1 - y0 + 1) as usize;
    let mut seen = vec![false; rows * width as usize];
    let at = |x: u32, y: u32| (y - y0) as usize * width as usize + x as usize;
    let mut stack: Vec<(u32, u32)> = (y0..=y1)
        .flat_map(|y| (x0..=x1).map(move |x| (x, y)))
        .filter(|&(x, y)| is_ground(x, y))
        .collect();
    let mut drawn: Option<[u32; 4]> = None;
    while let Some((x, y)) = stack.pop() {
        if std::mem::replace(&mut seen[at(x, y)], true) {
            continue;
        }
        drawn = Some(match drawn {
            None => [x, y, x, y],
            Some([l, t, r, b]) => [l.min(x), t.min(y), r.max(x), b.max(y)],
        });
        let beside = [
            (x.checked_sub(1), Some(y)),
            ((x + 1 < width).then_some(x + 1), Some(y)),
            (Some(x), (y > y0).then(|| y - 1)),
            (Some(x), (y < y1).then_some(y + 1)),
        ];
        for (x, y) in beside {
            if let (Some(x), Some(y)) = (x, y)
                && !seen[at(x, y)]
                && is_ground(x, y)
            {
                stack.push((x, y));
            }
        }
    }
    drawn
}

/// `image` with its selection taken away, so a pair is judged by its text and not by how far its
/// ground reaches: within each ground as drawn (`drawn_ground`, about each of `grounds`, a
/// picture's own boxes in its pixels), what blends the ground and the selection's ink becomes the
/// same blend of the paper and the text's ink, and in the pixel about it, where its edge is
/// antialiased, what blends the paper and the ground becomes the paper. Within a ground the paper
/// itself is left as it is, where a ground found reaches over the paper beside it. Both pictures
/// of a pair are taken through it alike.
fn unselected(image: &RgbaImage, grounds: &[Rect], colours: &Colours, scale: f32) -> RgbaImage {
    assert!(
        distance(colours.selected, colours.paper) > PAPER_TOLERANCE * 2.,
        "the selection's ink is too near the paper to be told from it"
    );
    let drawn: Vec<[u32; 4]> = grounds
        .iter()
        .filter_map(|&ground| drawn_ground(image, ground, colours.ground, GROUND_REACH * scale))
        .collect();
    let within = |[left, top, right, bottom]: [u32; 4], x: u32, y: u32, by: u32| {
        left.saturating_sub(by) <= x
            && x <= right + by
            && top.saturating_sub(by) <= y
            && y <= bottom + by
    };
    let mut out = image.clone();
    for (x, y, pixel) in out.enumerate_pixels_mut() {
        let colour: [f32; 3] = std::array::from_fn(|i| f32::from(pixel[i]) / 255.);
        let inside = drawn.iter().any(|&ground| within(ground, x, y, 0));
        let edge = drawn.iter().any(|&ground| within(ground, x, y, 1));
        let to = if inside && distance(colour, colours.paper) >= PAPER_TOLERANCE {
            let (off, t) = along(colour, colours.ground, colours.selected);
            (off < BLEND_TOLERANCE).then(|| {
                std::array::from_fn(|i| colours.paper[i] + t * (colours.ink[i] - colours.paper[i]))
            })
        } else if edge && !inside {
            let (off, _) = along(colour, colours.paper, colours.ground);
            (off < BLEND_TOLERANCE).then_some(colours.paper)
        } else {
            None
        };
        if let Some(to) = to {
            let to: [f32; 3] = to;
            for i in 0..3 {
                pixel[i] = (to[i] * 255.).round() as u8;
            }
        }
    }
    out
}

/// Draws a selected case again with its selection in two colours no case is drawn in, on a paper
/// of a third, and says what is wrong where its ground does not hold what it selects: a selected
/// grapheme's box showing the paper, anything off the ground drawn otherwise than with nothing
/// selected, as the selection's ink on a glyph reaching past the ground would be, or that part of
/// the glyph left out, or a selected glyph on the ground left in the text's ink. Which glyphs are
/// selected is told by drawing the selected bytes alone. Answers how many pixels of the selected glyphs lie off the ground, drawn in
/// the text's own ink there, as a browser draws them.
fn coverage(
    cx: &mut HeadlessAppContext,
    case: &CorpusCase,
    chosen: bool,
    right_to_left: bool,
    selected: Range<usize>,
    saved: &Path,
) -> Result<usize, String> {
    let ground = Rgba {
        r: 0.,
        g: 1.,
        b: 0.,
        a: 1.,
    };
    let ink = Rgba {
        r: 1.,
        g: 0.,
        b: 1.,
        a: 1.,
    };
    // A glyph's own white or grey, such as a colour emoji's, is never taken for a gap in the
    // ground on this.
    let paper = Rgba {
        r: 0.,
        g: 0.,
        b: 1.,
        a: 1.,
    };
    // What the selected bytes alone are drawn in.
    let lone = Rgba {
        r: 1.,
        g: 0.,
        b: 0.,
        a: 1.,
    };
    let mut picture = |selected: Option<Range<usize>>, only: Option<(Range<usize>, Rgba)>| {
        let drawn = Rc::new(RefCell::new(Drawn::default()));
        let image = draw(
            cx,
            Picture {
                text: case.text.clone().into(),
                chosen,
                right_to_left,
                selected,
                colours: Some(theme::Selection { ground, ink }),
                paper: Some(paper),
                only,
                drawn: drawn.clone(),
            },
        );
        (image, drawn.take())
    };
    let (image, drawn) = picture(Some(selected.clone()), None);
    let (plain, _) = picture(None, None);
    let (alone, _) = picture(None, Some((selected, lone)));
    let (paper, lone) = (channels(paper), channels(lone));
    let text = cx.update(|cx| channels(cx.tokens().ink.into()));
    let colour = |image: &RgbaImage, x: u32, y: u32| -> [f32; 3] {
        let pixel = image.get_pixel(x, y);
        std::array::from_fn(|i| f32::from(pixel[i]) / 255.)
    };
    let mut bare = 0;
    for &[left, top, right, bottom] in &drawn.graphemes {
        // A pixel the box's edge cuts is the ground blended with whatever is beside it.
        for y in (top.ceil() as u32 + 1)..(bottom.floor() as u32).saturating_sub(1) {
            for x in (left.ceil() as u32 + 1)..(right.floor() as u32).saturating_sub(1) {
                if x < image.width()
                    && y < image.height()
                    && distance(colour(&image, x, y), paper) < BLEND_TOLERANCE
                {
                    bare += 1;
                }
            }
        }
    }
    // How much of a pixel a selected glyph drawn in the text's colour covers: in the lone colour
    // with the selected bytes alone, and in the text's with nothing selected. A colour glyph keeps
    // its own colours in both, so none of its pixels is in both of these.
    let covered = |x: u32, y: u32| {
        let (off, t) = along(colour(&alone, x, y), paper, lone);
        let (plain_off, plain_t) = along(colour(&plain, x, y), paper, text);
        if off < BLEND_TOLERANCE && plain_off < BLEND_TOLERANCE {
            t.min(plain_t)
        } else {
            0.
        }
    };
    let (mut changed, mut reaching, mut uninked) = (0, 0, 0);
    let ground = channels(ground);
    for (x, y, _) in image.enumerate_pixels() {
        let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
        let within = |reach: f32| {
            drawn.grounds.iter().any(|&[left, top, right, bottom]| {
                left - reach <= cx
                    && cx <= right + reach
                    && top - reach <= cy
                    && cy <= bottom + reach
            })
        };
        if within(-1.) {
            // A selected glyph's own ink, inside the ground, is drawn in the selection's ink, not
            // in the text's.
            if covered(x, y) > 0.5 {
                let (off, t) = along(colour(&image, x, y), ground, text);
                if off < BLEND_TOLERANCE && t > 0.5 {
                    uninked += 1;
                }
            }
        }
        if within(1.) {
            continue;
        }
        if distance(colour(&image, x, y), colour(&plain, x, y)) > BLEND_TOLERANCE {
            changed += 1;
        }
        if covered(x, y) > 0.25 {
            reaching += 1;
        }
    }
    if bare == 0 && changed == 0 && uninked == 0 {
        return Ok(reaching);
    }
    image.save(saved).unwrap();
    Err(format!(
        "FAIL: {bare} pixels of selected graphemes' boxes show the paper, {changed} off the \
         ground are drawn otherwise than with nothing selected, and {uninked} of selected glyphs \
         on the ground are in the text's ink rather than the selection's (drawn in {})",
        saved.display()
    ))
}

/// Red where only Chromium drew, cyan where only GPUI did, dark where both did.
fn difference(chromium: &RgbaImage, gpui: &RgbaImage, paper: Rgba) -> RgbaImage {
    let paper = [paper.r, paper.g, paper.b];
    let ink = |pixel: &Pixel<u8>| {
        let squared: f32 = (0..3)
            .map(|channel| (f32::from(pixel[channel]) / 255. - paper[channel]).powi(2))
            .sum();
        (squared / 3.).sqrt().min(1.)
    };
    RgbaImage::from_fn(chromium.width(), chromium.height(), |x, y| {
        let (c, g) = (ink(chromium.get_pixel(x, y)), ink(gpui.get_pixel(x, y)));
        let channel = |value: f32| (255. * (1. - value)).round() as u8;
        Pixel([channel(g), channel(c), channel(c), 255])
    })
}

fn compare(directory: &Path) -> bool {
    let (mut cx, _) = app();
    let paper = cx.update(|cx| cx.tokens().surface);
    let colours = cx.update(|cx| {
        let tokens = cx.tokens();
        let selection = theme::selection(tokens);
        Colours {
            paper: channels(tokens.surface),
            ink: channels(tokens.ink),
            ground: channels(selection.ground),
            selected: channels(selection.ink),
        }
    });
    let mut passed = true;
    let mut scores = Vec::new();
    // The selected cases with a glyph reaching past its ground, by which the redraw of the
    // selection's ink clipped to the ground is tried.
    let mut reaches = Vec::new();
    for (case, chosen) in variants() {
        let range = selected(&case.text);
        let right_to_left = aspen_client_core::i18n::reads_right_to_left(&case.text);
        let pairs = [
            ("", None),
            (".selected", Some(range)),
            (".typescript", None),
        ];
        let pairs = if chosen { &pairs[..2] } else { &pairs[..] };
        for (variant, selected) in pairs.iter().cloned() {
            let name = format!("{}{variant}", case.id);
            let chromium_path = directory.join(format!("{name}.chromium.png"));
            let chromium = image::open(&chromium_path)
                .unwrap_or_else(|error| {
                    panic!("{}: {error}. Run text_pixels.mjs.", chromium_path.display())
                })
                .to_rgba8();
            let drawn = Rc::new(RefCell::new(Drawn::default()));
            let gpui = draw(
                &mut cx,
                Picture {
                    text: case.text.clone().into(),
                    chosen,
                    right_to_left,
                    selected: selected.clone(),
                    colours: None,
                    paper: None,
                    only: None,
                    drawn: drawn.clone(),
                },
            );
            gpui.save(directory.join(format!("{name}.gpui.png")))
                .unwrap();
            assert_eq!(
                gpui.dimensions(),
                chromium.dimensions(),
                "{name}: GPUI's picture and Chromium's are not the same size"
            );
            let scale = gpui.width() as f32 / WIDTH as f32;
            // A selected pair is compared by its text alone: each picture's selection, where
            // that picture drew it, is taken back to the paper and the text's own ink, so the
            // two grounds' extents, which differ by design (`Picture`), are not scored, and the
            // glyphs' shapes, places, and colours are, as in the unselected pairs.
            let (chromium, gpui) = if let Some(range) = selected.clone() {
                let rects_path = directory.join(format!("{name}.rects.json"));
                let chromium_grounds: Vec<Rect> = serde_json::from_str::<Vec<Rect>>(
                    &std::fs::read_to_string(&rects_path).unwrap_or_else(|error| {
                        panic!("{}: {error}. Run text_pixels.mjs.", rects_path.display())
                    }),
                )
                .unwrap()
                .into_iter()
                .map(|css| css.map(|edge| edge * scale))
                .collect();
                let chromium = unselected(&chromium, &chromium_grounds, &colours, scale);
                let gpui_unselected = unselected(&gpui, &drawn.borrow().grounds, &colours, scale);
                match coverage(
                    &mut cx,
                    &case,
                    chosen,
                    right_to_left,
                    range,
                    &directory.join(format!("{name}.coverage.png")),
                ) {
                    Ok(0) => {}
                    Ok(reaching) => reaches.push(format!("{name} ({reaching} pixels)")),
                    Err(fault) => {
                        println!("{name}: {fault}");
                        passed = false;
                    }
                }
                chromium
                    .save(directory.join(format!("{name}.chromium.unselected.png")))
                    .unwrap();
                gpui_unselected
                    .save(directory.join(format!("{name}.gpui.unselected.png")))
                    .unwrap();
                (chromium, gpui_unselected)
            } else {
                (chromium, gpui)
            };
            let score = score(
                &ink(&chromium, paper, scale),
                &ink(&gpui, paper, scale),
                gpui.width() as usize,
                scale,
            );
            let diff = directory.join(format!("{name}.diff.png"));
            let known = KNOWN
                .iter()
                .find(|(known, _)| *known == name)
                .map(|known| known.1);
            if score > THRESHOLD {
                passed &= known.is_some();
                difference(&chromium, &gpui, paper).save(&diff).unwrap();
            } else {
                passed &= known.is_none();
                if diff.exists() {
                    std::fs::remove_file(&diff).unwrap();
                }
            }
            scores.push((name, score, known));
        }
    }
    let names: Vec<&str> = scores.iter().map(|(name, ..)| name.as_str()).collect();
    for (known, _) in KNOWN {
        assert!(
            names.contains(&known),
            "KNOWN names {known}, which no case is"
        );
    }
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (name, score, known) in &scores {
        let verdict = match (*score > THRESHOLD, known) {
            (true, Some(why)) => format!("known: {why}"),
            (true, None) => "FAIL".to_owned(),
            (false, Some(_)) => "FAIL: passes now, so take it out of KNOWN".to_owned(),
            (false, None) => "ok".to_owned(),
        };
        println!("{score:.3} {name} {verdict}");
    }
    if reaches.is_empty() {
        println!("FAIL: no selected glyph reaches past its ground, so clipping to it is untried");
        passed = false;
    } else {
        println!(
            "selected glyphs reach past the ground in {}",
            reaches.join(", ")
        );
    }
    println!(
        "threshold {THRESHOLD}; pictures and the differences of those over it in {}",
        directory.display()
    );
    passed
}
