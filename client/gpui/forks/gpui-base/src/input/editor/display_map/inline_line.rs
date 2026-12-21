//! A visual row whose offsets remain in source UTF-8 bytes.
use gpui::{App, Hsla, Pixels, Point, ShapedLine, SharedString, TextAlign, Window, point, px};
use smallvec::{SmallVec, smallvec};
use std::{ops::Range, rc::Rc};

use super::cell_index::CellIndex;

/// What [`InputLine::paint_pass`] draws.
#[derive(Clone, Copy)]
enum Pass<'a> {
    Background,
    Glyphs,
    /// The glyphs, the bytes of these ranges in the row's indices drawn in the ink.
    Selected(&'a [Range<usize>], Hsla),
}

pub(crate) struct InlineFragment {
    pub(crate) range: Range<usize>,
    pub(crate) x: Pixels,
    pub(crate) width: Pixels,
    pub(crate) text: Option<ShapedLine>,
    /// An unshaped span of a windowed long line, measured cell by cell.
    pub(crate) cells: Option<Rc<CellIndex>>,
    /// For an inlay, whose `range` is empty: whether the caret at its offset is drawn
    /// before it rather than after.
    pub(crate) caret_before: bool,
}

impl InlineFragment {
    fn x_for_index(&self, ix: usize) -> Pixels {
        if let Some(cells) = &self.cells {
            // Measured span: relative to the fragment so it joins its neighbours.
            return self.x + cells.x_for_byte(ix.max(self.range.start))
                - cells.x_for_byte(self.range.start);
        }
        self.x
            + self.text.as_ref().map_or(
                if ix <= self.range.start {
                    px(0.)
                } else {
                    self.width
                },
                |line| line.x_for_index(ix.saturating_sub(self.range.start)),
            )
    }
}

pub(crate) struct InputLine {
    pub(crate) len: usize,
    pub(crate) width: Pixels,
    pub(crate) text: SharedString,
    content: Content,
}
// A shaped row is boxed: `ShapedLine` keeps its decoration runs inline, kilobytes
// per row, and a long wrapped line lays out tens of thousands of unshaped rows
// that would otherwise each be that large. Only shaped rows near the viewport
// pay the allocation.
enum Content {
    Text(Box<ShapedLine>),
    Inline(Vec<InlineFragment>),
}
impl From<ShapedLine> for InputLine {
    fn from(line: ShapedLine) -> Self {
        Self {
            len: line.len,
            width: line.width,
            text: line.text.clone(),
            content: Content::Text(Box::new(line)),
        }
    }
}
impl InputLine {
    pub(crate) fn inline(text: SharedString, fragments: Vec<InlineFragment>) -> Self {
        let width = fragments.last().map_or(px(0.), |f| f.x + f.width);
        Self {
            len: text.len(),
            text,
            width,
            content: Content::Inline(fragments),
        }
    }
    /// A long monospace line of which only `shaped` (covering `window`) was
    /// shaped. The bytes before and after the window keep exact cell geometry from `cells`, so
    /// carets, selections, and hit testing work anywhere on the line without shaping all of it.
    pub(crate) fn windowed(cells: Rc<CellIndex>, window: Range<usize>, shaped: ShapedLine) -> Self {
        let len = cells.text().len();
        let start_x = cells.x_for_byte(window.start);
        let mut fragments = Vec::with_capacity(3);
        if window.start > 0 {
            fragments.push(InlineFragment {
                range: 0..window.start,
                x: px(0.),
                width: start_x,
                text: None,
                cells: Some(cells.clone()),
                caret_before: false,
            });
        }
        let shaped_width = shaped.width;
        let end = window.end;
        fragments.push(InlineFragment {
            range: window,
            x: start_x,
            width: shaped_width,
            text: Some(shaped),
            cells: None,
            caret_before: false,
        });
        if end < len {
            // Anchored on the cell grid (which the shaped window matches for a verified
            // monospace line), so every unshaped byte keeps its exact column position.
            let end_x = cells.x_for_byte(end);
            fragments.push(InlineFragment {
                range: end..len,
                x: end_x,
                width: (cells.width() - end_x).max(px(0.)),
                text: None,
                cells: Some(cells.clone()),
                caret_before: false,
            });
        }
        let width = fragments.last().map_or(px(0.), |f| f.x + f.width);
        Self {
            len,
            text: cells.text().clone(),
            width,
            content: Content::Inline(fragments),
        }
    }

    /// Whether this row is a windowed long line with unshaped, cell-measured spans.
    pub(crate) fn is_windowed(&self) -> bool {
        matches!(&self.content, Content::Inline(fragments) if fragments.iter().any(|f| f.cells.is_some()))
    }

    /// Byte ranges of this row that are painted with shaped glyphs.
    pub(crate) fn shaped_ranges(&self) -> Vec<Range<usize>> {
        match &self.content {
            Content::Text(_) => vec![0..self.len],
            Content::Inline(fragments) => fragments
                .iter()
                .filter(|f| f.text.is_some())
                .map(|f| f.range.clone())
                .collect(),
        }
    }

    /// A row away from the viewport, keeping its length without being shaped.
    ///
    /// It has no glyphs and no width: it is never painted where it can be seen, and only its
    /// length is needed to place the rows after it.
    pub(crate) fn unshaped(len: usize) -> Self {
        Self {
            len,
            width: px(0.),
            text: SharedString::default(),
            content: Content::Inline(Vec::new()),
        }
    }
    pub(crate) fn x_for_index(&self, ix: usize) -> Pixels {
        match &self.content {
            Content::Text(line) => line.x_for_index(ix),
            Content::Inline(fragments) => {
                for f in fragments {
                    if ix < f.range.end || (ix == f.range.start && f.caret_before) {
                        return f.x_for_index(ix);
                    }
                }
                self.width
            }
        }
    }
    /// Aspen fork: what a selection of `range` covers on this row, left to right: a span for
    /// each run of adjacent selected clusters ([`ShapedLine::selected_spans`]), so a selection
    /// across a change of direction is drawn over the text it holds rather than from one caret
    /// to the other. An inlay counts as selected where [`Self::x_for_index`] puts it between
    /// the selection's carets.
    pub(crate) fn selected_spans(&self, range: Range<usize>) -> SmallVec<[Range<Pixels>; 2]> {
        let fragments = match &self.content {
            Content::Text(line) => return line.selected_spans(range),
            Content::Inline(fragments) => fragments,
        };
        let mut spans: SmallVec<[Range<Pixels>; 2]> = SmallVec::new();
        for f in fragments {
            let fragment_spans: SmallVec<[Range<Pixels>; 2]> = if f.range.is_empty() {
                let at = f.range.start;
                let selected = (range.start < at || (range.start == at && f.caret_before))
                    && (at < range.end || (at == range.end && !f.caret_before));
                if !selected {
                    continue;
                }
                smallvec![f.x..f.x + f.width]
            } else {
                let start = range.start.max(f.range.start);
                let end = range.end.min(f.range.end);
                if start >= end {
                    continue;
                }
                match (&f.text, &f.cells) {
                    (Some(line), None) => line
                        .selected_spans(start - f.range.start..end - f.range.start)
                        .into_iter()
                        .map(|span| f.x + span.start..f.x + span.end)
                        .collect(),
                    _ => smallvec![f.x_for_index(start)..f.x_for_index(end)],
                }
            };
            for span in fragment_spans {
                match spans.last_mut() {
                    Some(last) if (last.end - span.start).abs() < px(0.01) => last.end = span.end,
                    _ => spans.push(span),
                }
            }
        }
        spans
    }
    pub(crate) fn closest_index_for_x(&self, x: Pixels) -> usize {
        match &self.content {
            Content::Text(line) => line.closest_index_for_x(x),
            Content::Inline(fragments) => {
                for f in fragments {
                    if let Some(cells) = &f.cells
                        && x <= f.x + f.width
                    {
                        let local = x - f.x + cells.x_for_byte(f.range.start);
                        return cells
                            .closest_byte_for_x(local)
                            .clamp(f.range.start, f.range.end);
                    }
                    if x <= f.x + f.width {
                        // A click on an inlay lands on its offset.
                        return f.text.as_ref().filter(|_| !f.range.is_empty()).map_or(
                            if x - f.x < f.width / 2. {
                                f.range.start
                            } else {
                                f.range.end
                            },
                            |line| f.range.start + line.closest_index_for_x(x - f.x),
                        );
                    }
                }
                self.len
            }
        }
    }
    /// The left and right edges of the characters in `range`, which lie in one fragment.
    /// Unlike [`Self::x_for_index`], an inlay at either end is outside them.
    pub(crate) fn x_range_for_chars(&self, range: Range<usize>) -> (Pixels, Pixels) {
        match &self.content {
            Content::Text(line) => (line.x_for_index(range.start), line.x_for_index(range.end)),
            Content::Inline(fragments) => fragments
                .iter()
                .find(|f| f.range.start <= range.start && range.start < f.range.end)
                .map_or((self.width, self.width), |f| {
                    (f.x_for_index(range.start), f.x_for_index(range.end))
                }),
        }
    }
    pub(crate) fn index_for_x(&self, x: Pixels) -> Option<usize> {
        match &self.content {
            Content::Text(line) => line.index_for_x(x),
            Content::Inline(_) => {
                (x >= px(0.) && x <= self.width).then(|| self.closest_index_for_x(x))
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint(
        &self,
        pos: Point<Pixels>,
        height: Pixels,
        align: TextAlign,
        width: Option<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint_pass(pos, height, align, width, Pass::Glyphs, window, cx);
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_background(
        &self,
        pos: Point<Pixels>,
        height: Pixels,
        align: TextAlign,
        width: Option<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint_pass(pos, height, align, width, Pass::Background, window, cx);
    }
    /// Aspen fork: [`Self::paint`], with the bytes of `selected` (in this row's indices) drawn
    /// in `ink`, from the same shaped glyphs ([`ShapedLine::paint_selected`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_selected(
        &self,
        pos: Point<Pixels>,
        height: Pixels,
        align: TextAlign,
        width: Option<Pixels>,
        selected: &[Range<usize>],
        ink: Hsla,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint_pass(
            pos,
            height,
            align,
            width,
            Pass::Selected(selected, ink),
            window,
            cx,
        );
    }
    #[allow(clippy::too_many_arguments)]
    fn paint_pass(
        &self,
        pos: Point<Pixels>,
        height: Pixels,
        align: TextAlign,
        width: Option<Pixels>,
        pass: Pass<'_>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // `covers` is the bytes of the row the shaped line draws: none for an inlay, whose text
        // is not the row's.
        let paint = |line: &ShapedLine,
                     covers: Range<usize>,
                     pos,
                     align,
                     width,
                     window: &mut Window,
                     cx: &mut App| {
            match pass {
                Pass::Background => {
                    let _ = line.paint_background(pos, height, align, width, window, cx);
                }
                Pass::Glyphs => {
                    let _ = line.paint(pos, height, align, width, window, cx);
                }
                Pass::Selected(selected, ink) => {
                    let (start, end) = (covers.start, covers.end);
                    let within: SmallVec<[Range<usize>; 2]> = selected
                        .iter()
                        .map(|range| {
                            range.start.clamp(start, end) - start
                                ..range.end.clamp(start, end) - start
                        })
                        .filter(|range| !range.is_empty())
                        .collect();
                    let _ =
                        line.paint_selected(pos, height, align, width, &within, ink, window, cx);
                }
            }
        };
        match &self.content {
            Content::Text(line) => paint(line, 0..line.len, pos, align, width, window, cx),
            Content::Inline(fragments) => {
                let remaining = (width.unwrap_or(self.width) - self.width).max(px(0.));
                let offset = match align {
                    TextAlign::Right => remaining,
                    TextAlign::Center => remaining / 2.,
                    _ => px(0.),
                };
                for f in fragments {
                    if let Some(line) = &f.text {
                        paint(
                            line,
                            f.range.clone(),
                            pos + point(offset + f.x, px(0.)),
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                }
            }
        }
    }
}
