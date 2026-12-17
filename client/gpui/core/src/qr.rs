//! QR codes as every one the app shows is drawn (`qrDrawing.ts`): modules at error correction
//! high, a four-module quiet zone, black on white whatever the theme, and Aspen's line mark in the
//! middle over a patch of modules left light, which error correction restores for the scanner.
//! The mark is the TypeScript client's own file, `client/brand/aspen-mark-line.svg`, drawn by
//! `scripts/export_icons.py`.

use qrcode::types::QrError;
use qrcode::{Color, EcLevel, QrCode};
use std::fmt::Write as _;
use std::sync::LazyLock;

/// Light modules around the code, as the QR standard asks for so a scanner finds its edge.
pub const QUIET_ZONE: usize = 4;

/// The share of the symbol's width the middle patch takes, mark and margin. Error correction at
/// high restores up to 30% of the code; a patch this wide covers under 7%, which leaves room for
/// a code photographed at an angle, scuffed, or printed small.
const PATCH_SHARE: f32 = 0.26;

/// Aspen's line mark: black strokes, no fill.
pub const MARK_SVG: &str = include_str!("../../../brand/aspen-mark-line.svg");

/// The mark's view box, its width over its height, and what is inside its root `<svg>` but its
/// `<title>`, which would name a code it is drawn in a second time.
struct Mark {
    view_box: String,
    aspect: f32,
    body: String,
}

static MARK: LazyLock<Mark> = LazyLock::new(|| {
    let document =
        roxmltree::Document::parse(MARK_SVG).expect("the line mark is a well-formed SVG");
    let root = document.root_element();
    assert_eq!(
        root.tag_name().name(),
        "svg",
        "the line mark's root is an <svg>"
    );
    let view_box = root
        .attribute("viewBox")
        .expect("the line mark has a view box")
        .to_owned();
    let sides: Vec<f32> = view_box
        .split_ascii_whitespace()
        .map(|side| {
            side.parse()
                .expect("the line mark's view box is four numbers")
        })
        .collect();
    let [_, _, width, height] = sides[..] else {
        panic!("the line mark's view box is four numbers");
    };
    let body = root
        .children()
        .filter(|child| !(child.is_element() && child.tag_name().name() == "title"))
        .map(|child| &MARK_SVG[child.range()])
        .collect();
    Mark {
        view_box,
        aspect: width / height,
        body,
    }
});

/// The square of modules left light in the middle, in modules from the drawing's corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patch {
    pub x: usize,
    pub size: usize,
}

/// Where the mark is drawn, in modules from the drawing's corner: one module of light inside the
/// patch, so its strokes never meet a dark module.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// A QR code laid out in module units, from which it is drawn on screen and saved.
#[derive(Debug, Clone)]
pub struct QrDrawing {
    extent: usize,
    /// Each module's darkness, a row at a time, the quiet zone and the patch light.
    dark: Vec<bool>,
    pub patch: Patch,
    pub mark: MarkBox,
}

impl QrDrawing {
    /// Lays out `text`; it fails only for text longer than any code holds.
    pub fn new(text: &str) -> Result<QrDrawing, QrError> {
        let code = QrCode::with_error_correction_level(text, EcLevel::H)?;
        let symbol = code.width();
        let extent = symbol + 2 * QUIET_ZONE;
        let mut size = (symbol as f32 * PATCH_SHARE).round() as usize;
        // The patch sits on the module grid, centred, so its width has the symbol's parity.
        if !(symbol - size).is_multiple_of(2) {
            size += 1;
        }
        let x = (extent - size) / 2;
        let in_patch = |at: usize| at >= x && at < x + size;
        let mut dark = vec![false; extent * extent];
        for (at, color) in code.to_colors().into_iter().enumerate() {
            let (row, column) = (at / symbol + QUIET_ZONE, at % symbol + QUIET_ZONE);
            dark[row * extent + column] =
                color == Color::Dark && !(in_patch(row) && in_patch(column));
        }
        let height = (size - 2) as f32;
        let width = height * MARK.aspect;
        Ok(QrDrawing {
            extent,
            dark,
            patch: Patch { x, size },
            mark: MarkBox {
                x: (extent as f32 - width) / 2.,
                y: (extent as f32 - height) / 2.,
                width,
                height,
            },
        })
    }

    /// Modules across, the quiet zone included.
    pub fn extent(&self) -> usize {
        self.extent
    }

    pub fn is_dark(&self, column: usize, row: usize) -> bool {
        self.dark[row * self.extent + column]
    }

    /// Each row's runs of dark modules, as `(row, first column, length)`: what is painted.
    pub fn dark_runs(&self) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        (0..self.extent).flat_map(move |row| {
            let line = &self.dark[row * self.extent..(row + 1) * self.extent];
            let mut runs = Vec::new();
            let mut column = 0;
            while column < line.len() {
                if line[column] {
                    let length = line[column..].iter().take_while(|dark| **dark).count();
                    runs.push((row, column, length));
                    column += length;
                } else {
                    column += 1;
                }
            }
            runs
        })
    }

    /// The code as a standalone SVG document, black on white, `pixels` across, its title and
    /// accessible name `title` (`qrSvgDocument`): what is saved, and what the PNG is made from.
    pub fn svg_document(&self, title: &str, pixels: u32) -> String {
        let extent = self.extent;
        let escaped = title
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('"', "&quot;");
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {extent} {extent}\" \
             width=\"{pixels}\" height=\"{pixels}\" shape-rendering=\"crispEdges\" \
             role=\"img\" aria-label=\"{escaped}\"><title>{escaped}</title>{}</svg>\n",
            self.svg_body()
        )
    }

    /// The code blurred past reading, `pixels` across, as a code that has stopped working is
    /// shown under what says so (`QrCode`'s `cover`, Tailwind's `blur-md`): blurred by
    /// `blur_pixels`, a Gaussian's standard deviation in the pixels it is drawn at. It names
    /// nothing, as what covers it says what it was.
    pub fn covered_document(&self, pixels: u32, blur_pixels: f32) -> String {
        let extent = self.extent;
        let deviation = blur_pixels * extent as f32 / pixels.max(1) as f32;
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {extent} {extent}\" \
             width=\"{pixels}\" height=\"{pixels}\" shape-rendering=\"crispEdges\">\
             <filter id=\"cover\"><feGaussianBlur stdDeviation=\"{deviation}\"/></filter>\
             <g filter=\"url(#cover)\">{}</g></svg>\n",
            self.svg_body()
        )
    }

    /// The white ground, the dark modules, and the mark, in module units.
    fn svg_body(&self) -> String {
        let extent = self.extent;
        let mut modules = String::new();
        for (row, column, length) in self.dark_runs() {
            let _ = write!(modules, "M{column} {row}h{length}v1h-{length}z");
        }
        let MarkBox {
            x,
            y,
            width,
            height,
        } = self.mark;
        let Mark { view_box, body, .. } = &*MARK;
        format!(
            "<rect width=\"{extent}\" height=\"{extent}\" fill=\"#ffffff\"/>\
             <path d=\"{modules}\" fill=\"#000000\"/>\
             <svg x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" viewBox=\"{view_box}\" \
             shape-rendering=\"geometricPrecision\">{body}</svg>"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIXELS_PER_MODULE: usize = 4;

    /// Reads `drawing` as a scanner would, from its modules alone: the patch is left light and
    /// the mark left out, so the scanner gets no help from it.
    fn scanned(drawing: &QrDrawing) -> Option<String> {
        let side = drawing.extent() * PIXELS_PER_MODULE;
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
            if drawing.is_dark(x / PIXELS_PER_MODULE, y / PIXELS_PER_MODULE) {
                0
            } else {
                255
            }
        });
        let grids = image.detect_grids();
        let [grid] = &grids[..] else {
            return None;
        };
        grid.decode().ok().map(|(_, text)| text)
    }

    /// Every size of code the app makes, and well past it, each at the shortest and the longest
    /// text it holds: an invite's link (the web client's address, a code of up to the
    /// deployment's `inviteCodeChars`, and `?at=` with a domain of up to 253 characters), a
    /// registration invite's, and a sign-in code's. Each larger size has a wider patch over a
    /// different arrangement of modules.
    #[test]
    fn every_size_scans_with_the_middle_left_for_the_mark() {
        let text = |length: usize| -> String {
            "https://chat.example.org/invite/"
                .chars()
                .chain(('a'..='z').chain('0'..='9').cycle())
                .take(length)
                .collect()
        };
        let extent = |length: usize| QrDrawing::new(&text(length)).unwrap().extent();
        // Each size's first and last length, the last found by halving, as a size grows with its
        // text.
        let mut ends = Vec::new();
        let mut first = 1;
        while first <= 480 {
            let size = extent(first);
            let (mut last, mut past) = (first, 481);
            while past - last > 1 {
                let middle = (last + past) / 2;
                if extent(middle) == size {
                    last = middle;
                } else {
                    past = middle;
                }
            }
            ends.push((first, last));
            first = last + 1;
        }
        let sizes = ends.len();
        for length in ends.into_iter().flat_map(|(first, last)| [first, last]) {
            let text = text(length);
            assert_eq!(
                scanned(&QrDrawing::new(&text).unwrap()).as_deref(),
                Some(text.as_str()),
                "{length} characters"
            );
        }
        assert!(sizes >= 15, "{sizes} sizes");
        for text in [
            "https://chat.example.org/invite/AbCdEfGhIjKlMnOp?at=chat.example.org:8443",
            "https://chat.example.org/register?invite=AbCdEfGhIjKlMnOp",
            "aspen://app/invite/abc123",
        ] {
            assert_eq!(
                scanned(&QrDrawing::new(text).unwrap()).as_deref(),
                Some(text)
            );
        }
    }

    #[test]
    fn the_patch_and_the_mark_are_centred_on_the_module_grid() {
        let drawing = QrDrawing::new("https://chat.example.org/invite/abc").unwrap();
        let (extent, patch, mark) = (drawing.extent(), drawing.patch, drawing.mark);
        assert_eq!(patch.x * 2 + patch.size, extent);
        assert!((mark.y * 2. + mark.height - extent as f32).abs() < 1e-4);
        assert!((mark.x * 2. + mark.width - extent as f32).abs() < 1e-4);
        assert_eq!(mark.height, (patch.size - 2) as f32);
        for at in patch.x..patch.x + patch.size {
            assert!(!drawing.is_dark(at, patch.x) && !drawing.is_dark(patch.x, at));
        }
        for at in 0..QUIET_ZONE {
            assert!((0..extent).all(|along| !drawing.is_dark(along, at)));
        }
    }

    #[test]
    fn the_document_holds_the_mark_once_and_its_title_escaped() {
        let svg = QrDrawing::new("hello")
            .unwrap()
            .svg_document("Invite <\"x\"> & co", 512);
        let document = roxmltree::Document::parse(&svg).unwrap();
        let root = document.root_element();
        assert_eq!(root.attribute("width"), Some("512"));
        assert_eq!(root.attribute("aria-label"), Some("Invite <\"x\"> & co"));
        let named = |name: &str| {
            document
                .descendants()
                .filter(|node| node.tag_name().name() == name)
                .count()
        };
        assert_eq!(named("svg"), 2);
        assert_eq!(named("title"), 1);
        let mark = root
            .children()
            .find(|node| node.tag_name().name() == "svg")
            .unwrap();
        assert_eq!(mark.attribute("viewBox"), Some("0 0 176 202"));
        assert!(
            mark.descendants()
                .any(|node| node.attribute("stroke") == Some("#000000"))
        );
    }
}
