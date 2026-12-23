//! Aspen fork: a line's clusters, from which GPUI lays out text in either direction and answers
//! where an index is drawn, which index is at a point, and what a selection covers.
//!
//! A platform's text system shapes a line and places its glyphs in the order its own bidi
//! algorithm chose. GPUI takes from it only each cluster's glyphs and width, and places the
//! clusters itself: in the order UAX #9 gives (here `unicode-bidi` over ICU4X's bidi classes),
//! a line at a time, so that a wrapped paragraph's rows each hold the next run of its text in
//! reading order and are each reordered on their own (UAX #9, L1 and L2), as browsers do. A
//! cluster starts on a grapheme boundary (UAX #29), so a caret, a selection, or a wrap never falls
//! inside one.
//!
//! The widths are exact where the text system gives each glyph's [`GlyphMetrics`] (cosmic-text's,
//! on Linux, Android, and the web); elsewhere they are measured between the clusters' leftmost
//! glyphs, which a mark reaching back past its base's start throws off by the reach.
//!
//! The room a run takes beyond its glyphs ([`crate::RunSpacing`]) is added to its clusters'
//! widths ([`Clusters::space`]), so everything answered from the clusters counts it.

use crate::{FontId, GlyphId, GlyphMetrics, LineLayout, Pixels, Point, ShapedGlyph, ShapedGlyphs};
use crate::{ShapedRun, Spaced, WrapBoundary, point, px};
use icu_properties::CodePointMapData;
use icu_properties::props::BidiClass as IcuBidiClass;
use icu_segmenter::GraphemeClusterSegmenter;
use smallvec::SmallVec;
use std::ops::Range;
use unicode_bidi::{BidiClass, BidiInfo, Level};

/// A line's clusters, in logical order, covering its whole text.
#[derive(Debug, Clone)]
pub(crate) struct Clusters {
    clusters: Vec<Cluster>,
    /// Every grapheme boundary (UAX #29) of the text, its start and end among them.
    graphemes: Vec<usize>,
    paragraph_level: Level,
    len: usize,
}

/// A run of text drawn as one: whole graphemes, and every glyph shaped from them.
#[derive(Debug, Clone)]
struct Cluster {
    range: Range<usize>,
    /// The level UAX #9 resolves its text to, before a line's reordering.
    level: Level,
    kind: Kind,
    width: Pixels,
    glyphs: SmallVec<[ClusterGlyph; 1]>,
}

/// What a cluster is to UAX #9's L1, which sets some text at a line's end to the paragraph's
/// level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A segment or paragraph separator (S or B), set to the paragraph's level wherever it is.
    Separator,
    /// Whitespace or isolate controls (WS, FSI, LRI, RLI, PDI, BN), set to the paragraph's level
    /// at a line's end and before a separator.
    Whitespace,
    Other,
}

#[derive(Debug, Clone)]
struct ClusterGlyph {
    font_id: FontId,
    id: GlyphId,
    index: usize,
    is_emoji: bool,
    /// From the cluster's pen at the line's baseline.
    offset: Point<Pixels>,
}

/// One row of laid out text: a run of the text in logical order, its clusters in the order they
/// are drawn.
#[derive(Debug, Clone)]
pub(crate) struct Row {
    /// The bytes it holds.
    pub range: Range<usize>,
    /// Its clusters from left to right, each with where its pen starts from the row's start and
    /// its level once the row is reordered.
    placed: Vec<Placed>,
    /// The width of its clusters. The spaces a left-to-right row breaks at hang past it, as in a
    /// browser, so that centred and right-aligned rows line up by their words; a right-to-left
    /// row's, which are drawn at its left, are counted.
    pub width: Pixels,
}

#[derive(Debug, Clone, Copy)]
struct Placed {
    cluster: usize,
    x: Pixels,
    level: Level,
}

impl Clusters {
    /// The clusters of `layout`, a platform's shaping of `text`, in a paragraph whose direction
    /// `rtl` sets, or its first strong letter where `None` (UAX #9, P2 and P3).
    pub fn new(text: &str, layout: &LineLayout, rtl: Option<bool>) -> Self {
        let len = text.len();
        let graphemes: Vec<usize> = GraphemeClusterSegmenter::new().segment_str(text).collect();
        let bidi_classes = CodePointMapData::<IcuBidiClass>::new();
        let info = BidiInfo::new_with_data_source(
            &bidi_classes,
            text,
            rtl.map(|rtl| if rtl { Level::rtl() } else { Level::ltr() }),
        );
        let paragraph_level = info.paragraphs.first().map_or(
            rtl.map_or(
                Level::ltr(),
                |rtl| {
                    if rtl { Level::rtl() } else { Level::ltr() }
                },
            ),
            |paragraph| paragraph.level,
        );

        struct Source {
            glyph: ShapedGlyph,
            font_id: FontId,
            metrics: Option<GlyphMetrics>,
        }
        let mut sources = Vec::new();
        let mut exact = true;
        for run in &layout.runs {
            let metrics = run.glyphs.metrics();
            exact &= metrics.is_some();
            for (ix, glyph) in run.glyphs.iter().enumerate() {
                sources.push(Source {
                    glyph: glyph.clone(),
                    font_id: run.font_id,
                    metrics: metrics.map(|metrics| metrics[ix]),
                });
            }
        }

        // Each cluster starts where a glyph's cluster does and a grapheme does; text with no
        // glyph of its own belongs to the cluster before it.
        let mut starts: Vec<usize> = sources
            .iter()
            .map(|source| source.glyph.index)
            .filter(|index| graphemes.binary_search(index).is_ok() && *index < len)
            .collect();
        if len > 0 {
            starts.push(0);
        }
        starts.sort_unstable();
        starts.dedup();

        let mut clusters: Vec<Cluster> = starts
            .iter()
            .enumerate()
            .map(|(ix, &start)| {
                let end = starts.get(ix + 1).copied().unwrap_or(len);
                Cluster {
                    range: start..end,
                    level: info.levels[start],
                    kind: kind(&info.original_classes[start..end], &text[start..end]),
                    width: Pixels::ZERO,
                    glyphs: SmallVec::new(),
                }
            })
            .collect();

        // Each cluster's pen: the leftmost glyph's pen, or position where the text system gave
        // no pens.
        let mut pens: Vec<Option<Pixels>> = vec![None; clusters.len()];
        let cluster_of = |index: usize| starts.partition_point(|&start| start <= index) - 1;
        for source in &sources {
            let ix = cluster_of(source.glyph.index.min(len.saturating_sub(1)));
            let pen = match (exact, source.metrics) {
                (true, Some(metrics)) => {
                    clusters[ix].width += metrics.advance;
                    metrics.pen_x
                }
                _ => source.glyph.position.x,
            };
            pens[ix] = Some(pens[ix].map_or(pen, |known: Pixels| known.min(pen)));
        }
        if !exact {
            // Each cluster reaches to the next one drawn to its right.
            let mut by_x: Vec<usize> = (0..clusters.len())
                .filter(|&ix| pens[ix].is_some())
                .collect();
            by_x.sort_by(|&a, &b| pens[a].unwrap().0.total_cmp(&pens[b].unwrap().0));
            for (order, &ix) in by_x.iter().enumerate() {
                let next = by_x
                    .get(order + 1)
                    .map_or(layout.width, |&next| pens[next].unwrap());
                clusters[ix].width = (next - pens[ix].unwrap()).max(Pixels::ZERO);
            }
        }
        for source in sources {
            let ix = cluster_of(source.glyph.index.min(len.saturating_sub(1)));
            let pen = pens[ix].unwrap_or_default();
            clusters[ix].glyphs.push(ClusterGlyph {
                font_id: source.font_id,
                id: source.glyph.id,
                index: source.glyph.index,
                is_emoji: source.glyph.is_emoji,
                offset: point(source.glyph.position.x - pen, source.glyph.position.y),
            });
        }

        Self {
            clusters,
            graphemes,
            paragraph_level,
            len,
        }
    }

    /// Adds `spaced`'s room to the clusters each range covers: the letter spacing after each, the
    /// room before the range to the side of its first cluster where the range starts, and the
    /// room after to the side of its last where it ends, its glyphs moved past whatever room is
    /// at their left. A cluster of several graphemes shares its room among them, as it shares its
    /// width.
    pub fn space(&mut self, spaced: &[Spaced]) {
        for each in spaced {
            let first = self
                .clusters
                .partition_point(|cluster| cluster.range.end <= each.range.start);
            let end = self
                .clusters
                .partition_point(|cluster| cluster.range.start < each.range.end);
            if first >= end {
                continue;
            }
            for cluster in &mut self.clusters[first..end] {
                cluster.width += each.letter;
            }
            // A left-to-right range starts at its first cluster's left, a right-to-left one ends
            // at its last cluster's left.
            let starts_left = !self.clusters[first].level.is_rtl();
            let ends_left = self.clusters[end - 1].level.is_rtl();
            for (ix, room, at_left) in [
                (first, each.before, starts_left),
                (end - 1, each.after, ends_left),
            ] {
                let cluster = &mut self.clusters[ix];
                cluster.width += room;
                if at_left {
                    for glyph in &mut cluster.glyphs {
                        glyph.offset.x += room;
                    }
                }
            }
        }
    }

    /// Whether the paragraph runs right to left.
    pub fn is_rtl(&self) -> bool {
        self.paragraph_level.is_rtl()
    }

    /// The whole text as one row.
    pub fn row(&self) -> Row {
        self.row_of(0..self.clusters.len())
    }

    /// The text broken into rows no wider than `wrap_width` where it can be: each row ends at a
    /// break opportunity in `opportunities` (bytes a row may start at, UAX #14), with the spaces
    /// at its end left hanging past the width; where no opportunity comes before the width is
    /// reached, a row ends between graphemes. After `max_lines` rows, the last holds the rest.
    pub fn wrap(
        &self,
        wrap_width: Pixels,
        max_lines: Option<usize>,
        opportunities: impl IntoIterator<Item = usize>,
    ) -> Vec<Row> {
        let mut breakable = vec![false; self.clusters.len()];
        for index in opportunities {
            if let Ok(ix) = self
                .clusters
                .binary_search_by_key(&index, |cluster| cluster.range.start)
            {
                breakable[ix] = true;
            }
        }
        let mut rows = Vec::new();
        let mut start = 0;
        while start < self.clusters.len() {
            if max_lines.is_some_and(|max_lines| rows.len() + 1 >= max_lines) {
                break;
            }
            let mut width = Pixels::ZERO;
            let mut hanging = Pixels::ZERO;
            let mut end = self.clusters.len();
            let mut last_opportunity = None;
            for ix in start..self.clusters.len() {
                if ix > start && breakable[ix] {
                    last_opportunity = Some(ix);
                }
                let cluster = &self.clusters[ix];
                if cluster.kind == Kind::Whitespace {
                    hanging += cluster.width;
                } else {
                    width += hanging + cluster.width;
                    hanging = Pixels::ZERO;
                }
                if width > wrap_width && ix > start {
                    end = last_opportunity.unwrap_or(ix);
                    break;
                }
            }
            rows.push(self.row_of(start..end));
            start = end;
        }
        if start < self.clusters.len() || rows.is_empty() {
            rows.push(self.row_of(start..self.clusters.len()));
        }
        rows
    }

    /// The clusters `range` as a row: L1 sets its separators, and the whitespace at its end and
    /// before its separators, to the paragraph's level; L2 reverses each run at or above each odd
    /// level, from the highest down.
    fn row_of(&self, range: Range<usize>) -> Row {
        let mut levels: Vec<Level> = self.clusters[range.clone()]
            .iter()
            .map(|cluster| cluster.level)
            .collect();
        let mut trailing = true;
        for (offset, cluster) in self.clusters[range.clone()].iter().enumerate().rev() {
            match cluster.kind {
                Kind::Separator => {
                    levels[offset] = self.paragraph_level;
                    trailing = true;
                }
                Kind::Whitespace if trailing => levels[offset] = self.paragraph_level,
                Kind::Whitespace => {}
                Kind::Other => trailing = false,
            }
        }
        let order = BidiInfo::reorder_visual(&levels);
        let mut x = Pixels::ZERO;
        let placed = order
            .into_iter()
            .map(|offset| {
                let cluster = range.start + offset;
                let placed = Placed {
                    cluster,
                    x,
                    level: levels[offset],
                };
                x += self.clusters[cluster].width;
                placed
            })
            .collect();
        if range.end < self.clusters.len() && !self.is_rtl() {
            x = self.clusters[range.clone()]
                .iter()
                .rev()
                .take_while(|cluster| cluster.kind == Kind::Whitespace)
                .fold(x, |x, cluster| x - cluster.width);
        }
        let bytes = match (self.clusters.get(range.start), range.end.checked_sub(1)) {
            (Some(first), Some(last)) if range.end > range.start => {
                first.range.start..self.clusters[last].range.end
            }
            _ => self.len..self.len,
        };
        Row {
            range: bytes,
            placed,
            width: x,
        }
    }

    /// `rows` laid end to end as one line, each row's clusters in the order they are drawn, and
    /// where each row after the first starts. Painted with those boundaries, each row is drawn
    /// from its start (`paint_line`).
    pub fn lay_out(
        &self,
        rows: &[Row],
        model: &LineLayout,
    ) -> (LineLayout, SmallVec<[WrapBoundary; 1]>) {
        let mut runs: Vec<(FontId, Vec<ShapedGlyph>, Vec<GlyphMetrics>)> = Vec::new();
        let mut boundaries = SmallVec::new();
        let mut row_x = Pixels::ZERO;
        for (row_ix, row) in rows.iter().enumerate() {
            let mut first = row_ix > 0;
            for placed in &row.placed {
                let cluster = &self.clusters[placed.cluster];
                let pen = row_x + placed.x;
                for (glyph_ix, glyph) in cluster.glyphs.iter().enumerate() {
                    if first {
                        let same_run = runs.last().is_some_and(|run| run.0 == glyph.font_id);
                        boundaries.push(WrapBoundary {
                            run_ix: if same_run { runs.len() - 1 } else { runs.len() },
                            glyph_ix: if same_run {
                                runs.last().unwrap().1.len()
                            } else {
                                0
                            },
                        });
                        first = false;
                    }
                    let shaped = ShapedGlyph {
                        id: glyph.id,
                        position: point(pen + glyph.offset.x, glyph.offset.y),
                        index: glyph.index,
                        is_emoji: glyph.is_emoji,
                    };
                    // The first glyph carries the cluster's width, so that laying the line out
                    // again finds the same clusters.
                    let metrics = GlyphMetrics {
                        pen_x: pen,
                        advance: if glyph_ix == 0 {
                            cluster.width
                        } else {
                            Pixels::ZERO
                        },
                    };
                    match runs.last_mut() {
                        Some(run) if run.0 == glyph.font_id => {
                            run.1.push(shaped);
                            run.2.push(metrics);
                        }
                        _ => runs.push((glyph.font_id, vec![shaped], vec![metrics])),
                    }
                }
            }
            row_x += row.width;
        }
        let layout = LineLayout {
            font_size: model.font_size,
            width: row_x,
            ascent: model.ascent,
            descent: model.descent,
            runs: runs
                .into_iter()
                .map(|(font_id, glyphs, metrics)| ShapedRun {
                    font_id,
                    glyphs: ShapedGlyphs::from_vec_with_metrics(glyphs, metrics),
                })
                .collect(),
            len: model.len,
        };
        (layout, boundaries)
    }

    /// The grapheme boundary at or before `index`.
    fn grapheme_floor(&self, index: usize) -> usize {
        let at = self
            .graphemes
            .partition_point(|&boundary| boundary <= index);
        self.graphemes[at.saturating_sub(1)]
    }

    /// Where a caret at `index` is drawn in `row`, from the row's start: at the edge of the
    /// cluster `index` starts that comes first in its direction, or within a cluster of several
    /// graphemes (a ligature) at the share of its width the graphemes before `index` take. At the
    /// row's end, after its last cluster in reading order.
    pub fn caret_x(&self, row: &Row, index: usize) -> Pixels {
        let index = self.grapheme_floor(index.min(self.len));
        if row.placed.is_empty() {
            return Pixels::ZERO;
        }
        if index >= row.range.end {
            let last = row
                .placed
                .iter()
                .max_by_key(|placed| self.clusters[placed.cluster].range.start)
                .unwrap();
            let width = self.clusters[last.cluster].width;
            return if last.level.is_rtl() {
                last.x
            } else {
                last.x + width
            };
        }
        let Some(placed) = row.placed.iter().find(|placed| {
            let range = &self.clusters[placed.cluster].range;
            range.start <= index && index < range.end
        }) else {
            return Pixels::ZERO;
        };
        let cluster = &self.clusters[placed.cluster];
        let share = self.share(cluster, index);
        if placed.level.is_rtl() {
            placed.x + cluster.width * (1. - share)
        } else {
            placed.x + cluster.width * share
        }
    }

    /// How much of `cluster`'s graphemes come before `index`, from 0 to 1.
    fn share(&self, cluster: &Cluster, index: usize) -> f32 {
        let first = self.graphemes.partition_point(|&b| b < cluster.range.start);
        let last = self.graphemes.partition_point(|&b| b < cluster.range.end);
        let at = self.graphemes.partition_point(|&b| b < index);
        let count = last - first;
        if count == 0 {
            0.
        } else {
            (at - first) as f32 / count as f32
        }
    }

    /// The grapheme boundaries within `cluster` and where each is drawn from the row's start.
    fn stops(&self, placed: &Placed) -> SmallVec<[(usize, Pixels); 2]> {
        let cluster = &self.clusters[placed.cluster];
        let first = self.graphemes.partition_point(|&b| b < cluster.range.start);
        let last = self.graphemes.partition_point(|&b| b <= cluster.range.end);
        self.graphemes[first..last]
            .iter()
            .map(|&boundary| {
                let share = self.share(cluster, boundary);
                let x = if placed.level.is_rtl() {
                    placed.x + cluster.width * (1. - share)
                } else {
                    placed.x + cluster.width * share
                };
                (boundary, x)
            })
            .collect()
    }

    /// The grapheme boundary in `row` whose caret ([`Self::caret_x`]) is drawn nearest to `x`,
    /// from the row's start. Where the text changes direction a boundary meets two clusters
    /// drawn apart; it is judged only where its caret is drawn, at the cluster it starts (or, at
    /// the row's end, the edge of the row's logically last cluster), so the caret lands where
    /// the press was.
    pub fn closest_index(&self, row: &Row, x: Pixels) -> usize {
        let last = row
            .placed
            .iter()
            .map(|placed| self.clusters[placed.cluster].range.start)
            .max();
        let mut best = (row.range.start, Pixels::MAX);
        for placed in &row.placed {
            let range = &self.clusters[placed.cluster].range;
            for (index, stop) in self.stops(placed) {
                let drawn_here = index < range.end
                    || (index == row.range.end && Some(range.start) == last);
                let distance = (stop - x).abs();
                if drawn_here && distance < best.1 {
                    best = (index, distance);
                }
            }
        }
        best.0
    }

    /// The start of the grapheme drawn over `x` in `row`, from the row's start, or `None` past
    /// either end of the row.
    pub fn index_at(&self, row: &Row, x: Pixels) -> Option<usize> {
        let placed = row
            .placed
            .iter()
            .find(|placed| x >= placed.x && x < placed.x + self.clusters[placed.cluster].width)?;
        let stops = self.stops(placed);
        // The graphemes' starts, each the edge of its span that comes first in its direction.
        stops
            .windows(2)
            .find(|pair| {
                let (left, right) = (pair[0].1.min(pair[1].1), pair[0].1.max(pair[1].1));
                x >= left && x < right
            })
            .map(|pair| pair[0].0)
            .or_else(|| stops.first().map(|stop| stop.0))
    }

    /// The spans of `row` that `selected` covers, from the row's start, left to right: each run
    /// of adjacent clusters with a grapheme selected, the part of a ligature its selected
    /// graphemes take.
    pub fn selected_spans(
        &self,
        row: &Row,
        selected: Range<usize>,
    ) -> SmallVec<[Range<Pixels>; 2]> {
        let mut spans: SmallVec<[Range<Pixels>; 2]> = SmallVec::new();
        for placed in &row.placed {
            let cluster = &self.clusters[placed.cluster];
            let start = selected.start.max(cluster.range.start);
            let end = selected.end.min(cluster.range.end);
            if start >= end {
                continue;
            }
            let (from, to) = (
                self.share(cluster, start),
                self.share(cluster, end).max(
                    // A selection ending inside a cluster's last grapheme takes all of it.
                    if end == cluster.range.end { 1. } else { 0. },
                ),
            );
            let (left, right) = if placed.level.is_rtl() {
                (
                    placed.x + cluster.width * (1. - to),
                    placed.x + cluster.width * (1. - from),
                )
            } else {
                (
                    placed.x + cluster.width * from,
                    placed.x + cluster.width * to,
                )
            };
            match spans.last_mut() {
                Some(span) if (span.end - left).abs() < px(0.01) => span.end = right,
                _ => spans.push(left..right),
            }
        }
        spans
    }

    /// The row's glyphs, each with whether it is an emoji and where it is drawn from the row's
    /// start on its baseline, so a caller can measure their ink.
    pub fn row_glyphs<'a>(
        &'a self,
        row: &'a Row,
    ) -> impl Iterator<Item = (FontId, GlyphId, bool, Point<Pixels>)> + 'a {
        row.placed.iter().flat_map(move |placed| {
            self.clusters[placed.cluster]
                .glyphs
                .iter()
                .map(move |glyph| {
                    (
                        glyph.font_id,
                        glyph.id,
                        glyph.is_emoji,
                        point(placed.x + glyph.offset.x, glyph.offset.y),
                    )
                })
        })
    }

    /// The grapheme boundary a caret at `index` moves to with the arrow key towards the left
    /// (`left`) or the right, or `None` at the text's end that way. The key moves through the
    /// text in its logical order, forward towards the paragraph's end (the right in a
    /// left-to-right paragraph, the left in a right-to-left one), across rows, as Chromium moves
    /// a caret in a line whose direction is `auto`.
    pub fn arrow_neighbor(&self, index: usize, left: bool) -> Option<usize> {
        let index = self.grapheme_floor(index.min(self.len));
        if left == self.is_rtl() {
            self.graphemes
                .iter()
                .copied()
                .find(|&boundary| boundary > index)
        } else {
            self.graphemes
                .iter()
                .rev()
                .copied()
                .find(|&boundary| boundary < index)
        }
    }
}

fn kind(classes: &[BidiClass], text: &str) -> Kind {
    if classes
        .iter()
        .any(|class| matches!(class, BidiClass::S | BidiClass::B))
    {
        Kind::Separator
    } else if classes.iter().all(|class| {
        matches!(
            class,
            BidiClass::WS
                | BidiClass::FSI
                | BidiClass::LRI
                | BidiClass::RLI
                | BidiClass::PDI
                | BidiClass::BN
        )
    }) && !text.is_empty()
    {
        Kind::Whitespace
    } else {
        Kind::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` as a text system that gives each glyph's metrics lays it out: a glyph to a
    /// character, each 10px wide, in the order of the text.
    fn laid_out(text: &str) -> LineLayout {
        let (glyphs, metrics): (Vec<_>, Vec<_>) = text
            .char_indices()
            .enumerate()
            .map(|(n, (index, _))| {
                let pen = px(10. * n as f32);
                (
                    ShapedGlyph {
                        id: GlyphId(n as u32),
                        position: point(pen, px(0.)),
                        index,
                        is_emoji: false,
                    },
                    GlyphMetrics {
                        pen_x: pen,
                        advance: px(10.),
                    },
                )
            })
            .unzip();
        LineLayout {
            font_size: px(10.),
            width: px(10. * glyphs.len() as f32),
            ascent: px(8.),
            descent: px(2.),
            runs: vec![ShapedRun {
                font_id: FontId(0),
                glyphs: ShapedGlyphs::from_vec_with_metrics(glyphs, metrics),
            }],
            len: text.len(),
        }
    }

    fn carets(clusters: &Clusters, row: &Row) -> Vec<Pixels> {
        (0..=clusters.len)
            .filter(|index| clusters.graphemes.contains(index))
            .map(|index| clusters.caret_x(row, index))
            .collect()
    }

    fn glyphs_x(clusters: &Clusters, row: &Row) -> Vec<Pixels> {
        let mut x: Vec<_> = clusters.row_glyphs(row).map(|(.., at)| at.x).collect();
        x.sort_by(|a, b| a.0.total_cmp(&b.0));
        x
    }

    #[test]
    fn test_aspen_spacing_is_room_that_carets_and_selections_count() {
        let text = "abcd";
        let mut clusters = Clusters::new(text, &laid_out(text), None);
        clusters.space(&[Spaced {
            range: 1..3,
            letter: px(1.),
            before: px(3.),
            after: px(5.),
        }]);
        let row = clusters.row();
        // b takes its letter spacing and the room before the range, c its letter spacing and
        // the room after it.
        let xs = |x: &[f32]| x.iter().copied().map(px).collect::<Vec<_>>();
        assert_eq!(carets(&clusters, &row), xs(&[0., 10., 24., 40., 50.]));
        assert_eq!(row.width, px(50.));
        assert_eq!(glyphs_x(&clusters, &row), xs(&[0., 13., 24., 40.]));
        assert_eq!(
            clusters.selected_spans(&row, 1..3).as_slice(),
            [px(10.)..px(40.)]
        );
        assert_eq!(clusters.closest_index(&row, px(39.)), 3);

        // Laid out again from its own layout, as a wrapped line's rows are, the room stays.
        let (layout, _) = clusters.lay_out(&[row.clone()], &laid_out(text));
        assert_eq!(layout.width, px(50.));
        let again = Clusters::new(text, &layout, None);
        let again_row = again.row();
        assert_eq!(carets(&again, &again_row), carets(&clusters, &row));
        assert_eq!(glyphs_x(&again, &again_row), glyphs_x(&clusters, &row));
    }

    #[test]
    fn test_aspen_spacing_of_right_to_left_text_starts_at_its_right() {
        let text = "אבג";
        let mut clusters = Clusters::new(text, &laid_out(text), None);
        clusters.space(&[Spaced {
            range: 0..text.len(),
            letter: Pixels::ZERO,
            before: px(3.),
            after: px(5.),
        }]);
        let row = clusters.row();
        // ג, the last, is drawn leftmost, the room after the range at its left; א, the first,
        // rightmost, the room before the range at its right.
        assert_eq!(row.width, px(38.));
        assert_eq!(glyphs_x(&clusters, &row), [px(5.), px(15.), px(25.)]);
        assert_eq!(clusters.caret_x(&row, 0), px(38.));
        assert_eq!(clusters.caret_x(&row, text.len()), Pixels::ZERO);
    }

    #[test]
    fn test_aspen_spacing_wraps_with_the_room() {
        let text = "ab cd";
        let mut clusters = Clusters::new(text, &laid_out(text), None);
        // Without it the whole line is 50px wide.
        clusters.space(&[Spaced {
            range: 0..text.len(),
            letter: px(2.),
            before: Pixels::ZERO,
            after: Pixels::ZERO,
        }]);
        let rows = clusters.wrap(px(55.), None, [3]);
        assert_eq!(
            rows.iter().map(|row| row.range.clone()).collect::<Vec<_>>(),
            [0..3, 3..5]
        );
    }
}
