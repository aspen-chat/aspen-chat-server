//! A message's table laid out as a browser lays out an HTML table whose `table-layout` is `auto`,
//! as the TypeScript client's `.message-body table` is: each column as wide as the widest of its
//! cells' text unwrapped, and the table as wide as its columns. Where the line is narrower than
//! that, every column narrows from its widest towards the narrowest its cells' text wraps to, each
//! by the same share of the difference between the two (CSS Tables 3's interpolation between the
//! max-content and min-content guesses), and the text wraps within its cells. The table is never
//! narrower than its columns' narrowest, as a browser's is not.
//!
//! The arithmetic is taffy's. Each row is a flex row whose cells ([`ColumnCell`]) start at their
//! column's widest (`flex-basis`) and shrink by the difference between it and its narrowest:
//! flexbox shrinks an item in proportion to its `flex-shrink` times its basis, so a `flex-shrink`
//! of `(widest - narrowest) / widest` shares out what the row lacks in proportion to that
//! difference, and the narrowest is the floor (`min-width`). Every row is as wide as the table
//! ([`AutoTable`]), and a row written short of the table's columns ends in one cell standing for
//! the columns it lacks, drawing nothing, so every row narrows its columns alike and they line up.
//!
//! The narrowest is measured by the line wrapper that draws the text, wrapping it as tightly as
//! it can, so the browser's `overflow-wrap: anywhere` (`.message-body`) is answered with what
//! this client's text can actually be wrapped to.

use gpui_kit::*;
use std::cell::RefCell;
use std::rc::Rc;

/// The room a cell's box adds to its text across: `padding` at each side, inside a rule of
/// `rule` at each side, a cell after the first laid one rule over the one before it, as
/// `border-collapse` draws two neighbours' rules as one.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub padding: Rems,
    pub rule: Pixels,
}

/// How wide a column may be: no narrower than `least`, its text wrapped as tightly as it goes,
/// and no wider than `most`, its widest cell unwrapped. Each includes the cell's [`Frame`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Span {
    least: Pixels,
    most: Pixels,
}

impl Span {
    /// How a cell standing for these columns sits in its row, as the module's documentation says.
    fn style(self) -> Style {
        let mut style = Style {
            display: Display::Flex,
            flex_basis: self.most.into(),
            flex_grow: 0.,
            flex_shrink: if self.most > Pixels::ZERO {
                (self.most - self.least) / self.most
            } else {
                0.
            },
            ..Style::default()
        };
        style.min_size.width = self.least.into();
        style
    }
}

/// The columns of one table, measured by its [`AutoTable`] as it is laid out, before any of its
/// [`ColumnCell`]s, which read them.
#[derive(Clone, Default)]
pub struct Columns(Rc<RefCell<Vec<Span>>>);

impl Columns {
    /// The span of `columns` together: what a cell standing for them may be.
    fn span(&self, columns: std::ops::Range<usize>) -> Span {
        let spans = self.0.borrow();
        spans
            .get(columns)
            .unwrap_or_default()
            .iter()
            .fold(Span::default(), |sum, span| Span {
                least: sum.least + span.least,
                most: sum.most + span.most,
            })
    }
}

/// A cell's text as it is drawn: what is written, and the runs it is drawn in, which carry their
/// faces, so the text is measured as it is laid out.
pub struct CellText {
    pub column: usize,
    pub text: SharedString,
    pub runs: Vec<TextRun>,
}

/// A table of `count` columns whose rows are `child`'s, each a flex row of [`ColumnCell`]s
/// reading `columns`, which this measures from `cells` as it is laid out, in the text style the
/// cells inherit from where the table is drawn.
pub struct AutoTable {
    columns: Columns,
    count: usize,
    cells: Vec<CellText>,
    frame: Frame,
    child: AnyElement,
}

impl AutoTable {
    pub fn new(
        columns: Columns,
        count: usize,
        cells: Vec<CellText>,
        frame: Frame,
        child: impl IntoElement,
    ) -> Self {
        AutoTable {
            columns,
            count,
            cells,
            frame,
            child: child.into_any_element(),
        }
    }

    /// Each column's span, from the text of each of its cells.
    fn measure(&self, window: &Window) -> Vec<Span> {
        let rem = window.rem_size();
        let font_size = window.text_style().font_size.to_pixels(rem);
        // As taffy lays the cell's box out: its padding snapped to the device's pixels, and its
        // text's measure rounded up to them.
        let frame =
            window.pixel_snap(self.frame.padding.to_pixels(rem)) * 2. + self.frame.rule * 2.;
        let scale = window.scale_factor();
        let device_ceil = |width: Pixels| px((f32::from(width) * scale).ceil() / scale);
        let system = window.text_system();
        let mut spans = vec![Span::default(); self.count];
        for cell in &self.cells {
            let Some(span) = spans.get_mut(cell.column) else {
                continue;
            };
            // Text that fails to shape is measured as empty, as a text element measures it.
            let most = system
                .shape_text(cell.text.clone(), font_size, &cell.runs, None, None)
                .map(|lines| {
                    lines
                        .iter()
                        .map(|line| line.width())
                        .fold(Pixels::ZERO, Pixels::max)
                })
                .unwrap_or_default();
            let most = device_ceil(most);
            // Wrapped to no width at all, every row holds the least the wrapper puts on one: its
            // widest row is the narrowest the text goes.
            let least = system
                .shape_text(
                    cell.text.clone(),
                    font_size,
                    &cell.runs,
                    Some(Pixels::ZERO),
                    None,
                )
                .map(|lines| {
                    lines
                        .iter()
                        .flat_map(|line| {
                            (0..=line.wrap_boundaries().len())
                                .map(|row| -line.row_offset(row, TextAlign::Right, Pixels::ZERO))
                        })
                        .fold(Pixels::ZERO, Pixels::max)
                })
                .unwrap_or_default();
            let least = device_ceil(least).min(most);
            // A cell after the first lies a rule over the one before it.
            let overlap = if cell.column > 0 {
                self.frame.rule
            } else {
                Pixels::ZERO
            };
            span.least = span.least.max(least + frame - overlap);
            span.most = span.most.max(most + frame - overlap);
        }
        spans
    }
}

impl Element for AutoTable {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let spans = self.measure(window);
        *self.columns.0.borrow_mut() = spans;
        let whole = self.columns.span(0..self.count);
        let child = self.child.request_layout(window, cx);
        // As wide as its columns unwrapped, unless the line is narrower; never narrower than its
        // columns wrapped as tightly as they go.
        let mut style = Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Style::default()
        };
        style.size.width = whole.most.into();
        style.max_size.width = relative(1.).into();
        style.min_size.width = whole.least.into();
        (window.request_layout(style, [child], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// A cell of an [`AutoTable`]'s row, sized as its columns are: one column holding the cell
/// drawn, or, holding nothing, the columns a short row lacks. What it holds fills it (give it
/// `flex_1` and `min_w_0`), as tall as the row's tallest.
pub struct ColumnCell {
    columns: Columns,
    first: usize,
    /// Where the columns it stands for end; `None` for the table's last.
    end: Option<usize>,
    child: Option<AnyElement>,
}

impl ColumnCell {
    /// The cell of `column`, drawn by `child`.
    pub fn new(columns: &Columns, column: usize, child: impl IntoElement) -> Self {
        ColumnCell {
            columns: columns.clone(),
            first: column,
            end: Some(column + 1),
            child: Some(child.into_any_element()),
        }
    }

    /// The room of the columns from `first` to the table's last, which a row written short of
    /// them lacks: drawn as nothing.
    pub fn rest(columns: &Columns, first: usize) -> Self {
        ColumnCell {
            columns: columns.clone(),
            first,
            end: None,
            child: None,
        }
    }
}

impl Element for ColumnCell {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let end = self
            .end
            .unwrap_or_else(|| self.columns.0.borrow().len())
            .max(self.first);
        let style = self.columns.span(self.first..end).style();
        let child = self
            .child
            .as_mut()
            .map(|child| child.request_layout(window, cx));
        (window.request_layout(style, child, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.prepaint(window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    // `gpui_kit::*` names GPUI's `test` attribute, hence the standard one's full path below.
    use super::{AutoTable, CellText, ColumnCell, Columns, Frame};
    use crate::fonts::TEXT_FAMILY;
    use crate::selectable::tests::headless;
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::test::TestQueryExt as _;
    use gpui_kit::*;

    const FRAME: Frame = Frame {
        padding: rems(0.5),
        rule: px(1.),
    };

    /// A head of three columns over rows written short of them, the second wrapping where the
    /// table is narrowed, laid out in a line `width` wide.
    const ROWS: &[&[&str]] = &[
        &["Name", "What they did", "Year"],
        &[
            "Ada",
            "Wrote the first program for an engine that was never built",
        ],
        &["Grace"],
        &["Edsger", "Shortest paths", "1959"],
    ];

    struct Table {
        width: Pixels,
    }

    fn runs(text: &str) -> Vec<TextRun> {
        vec![TextRun {
            len: text.len(),
            font: font(TEXT_FAMILY),
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
            spacing: RunSpacing::default(),
        }]
    }

    impl Render for Table {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let columns = Columns::default();
            let count = ROWS.iter().map(|row| row.len()).max().unwrap();
            let mut cells = Vec::new();
            let rows = ROWS.iter().enumerate().map(|(row, written)| {
                let drawn = written.iter().enumerate().map(|(column, text)| {
                    cells.push(CellText {
                        column,
                        text: SharedString::from(*text),
                        runs: runs(text),
                    });
                    let cell = div()
                        .id(("cell", row * 10 + column))
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .px(FRAME.padding)
                        .border_1()
                        .when(column > 0, |cell| cell.ml(-FRAME.rule))
                        .child(StyledText::new(*text).with_runs(runs(text)));
                    ColumnCell::new(&columns, column, cell).into_any_element()
                });
                div()
                    .flex()
                    .children(drawn.collect::<Vec<_>>())
                    .when(written.len() < count, |row| {
                        row.child(ColumnCell::rest(&columns, written.len()))
                    })
            });
            let body = div().flex().flex_col().children(rows.collect::<Vec<_>>());
            div()
                .font_family(TEXT_FAMILY)
                .text_size(px(16.))
                .line_height(px(24.))
                .child(
                    div()
                        .id("line")
                        .test_support()
                        .w(self.width)
                        .flex()
                        .flex_col()
                        .child(AutoTable::new(columns, count, cells, FRAME, body)),
                )
        }
    }

    /// Each cell's bounds, by row and column, in a line `width` wide.
    fn laid_out(width: f32) -> Vec<Vec<Bounds<Pixels>>> {
        let mut cx = headless();
        let window: AnyWindowHandle = cx
            .open_window(size(px(1200.), px(800.)), move |_, cx| {
                cx.new(|_| Table { width: px(width) })
            })
            .unwrap()
            .into();
        cx.update_window(window, |_, window, cx| {
            let _ = window.draw(cx);
            let elements = window.elements();
            ROWS.iter()
                .enumerate()
                .map(|(row, written)| {
                    (0..written.len())
                        .map(|column| {
                            let id = ElementId::from(("cell", row * 10 + column));
                            elements
                                .iter()
                                .find(|element| element.path().last() == Some(&id))
                                .expect("the cell is drawn")
                                .bounds()
                        })
                        .collect()
                })
                .collect()
        })
        .unwrap()
    }

    /// Each column's left and right edges, read from its widest cells: the table's head.
    fn edges(cells: &[Vec<Bounds<Pixels>>]) -> Vec<(Pixels, Pixels)> {
        cells[0]
            .iter()
            .map(|cell| (cell.left(), cell.right()))
            .collect()
    }

    #[std::prelude::v1::test]
    fn columns_are_as_wide_as_their_widest_cell_and_line_up_across_short_rows() {
        let cells = laid_out(1100.);
        let head = edges(&cells);
        for (row, drawn) in cells.iter().enumerate() {
            for (column, cell) in drawn.iter().enumerate() {
                assert_eq!(
                    (cell.left(), cell.right()),
                    head[column],
                    "row {row}'s column {column} lines up with the head's"
                );
                assert_eq!(cell.size.height, px(26.), "row {row} is one line tall");
            }
        }
        // Neighbours share their rule, and the table ends where its last column does.
        assert_eq!(head[0].1 - px(1.), head[1].0);
        assert_eq!(head[1].1 - px(1.), head[2].0);
        let table = head[2].1 - head[0].0;
        assert!(
            table < px(700.),
            "the table is as wide as it holds: {table:?}"
        );
    }

    #[std::prelude::v1::test]
    fn a_narrow_line_narrows_each_column_by_the_same_share_of_its_slack() {
        let wide = edges(&laid_out(1100.));
        let most: Vec<Pixels> = wide.iter().map(|(left, right)| *right - *left).collect();
        let whole = wide[2].1 - wide[0].0;
        let line = whole - px(120.);
        let cells = laid_out(f32::from(line));
        let narrow = edges(&cells);
        assert_eq!(narrow[2].1 - narrow[0].0, line, "the table fills the line");
        let narrowed: Vec<Pixels> = narrow
            .iter()
            .zip(&most)
            .map(|((left, right), most)| *most - (*right - *left))
            .collect();
        // Each column gives up the same share of its slack, the room between its widest and its
        // narrowest, so the middle one, with the most text, gives up the most.
        let least: Vec<Pixels> = edges(&laid_out(40.))
            .iter()
            .map(|(left, right)| *right - *left)
            .collect();
        let slack: Vec<Pixels> = most
            .iter()
            .zip(&least)
            .map(|(most, least)| *most - *least)
            .collect();
        let share = 120. / f32::from(slack.iter().copied().fold(Pixels::ZERO, |a, b| a + b));
        assert!(
            narrowed[1] > narrowed[0] && narrowed[1] > narrowed[2],
            "{narrowed:?}"
        );
        for column in 0..3 {
            // Within the pixel each edge is snapped to.
            assert!(
                (f32::from(narrowed[column]) - share * f32::from(slack[column])).abs() <= 1.,
                "column {column} gives up {narrowed:?} of {slack:?}"
            );
        }
        assert!(
            (f32::from(narrowed.iter().copied().fold(Pixels::ZERO, |a, b| a + b)) - 120.).abs()
                < 0.5,
            "the columns give up what the line lacks: {narrowed:?}"
        );
        assert!(
            cells[1][1].size.height > px(26.),
            "the long cell wraps: {:?}",
            cells[1][1]
        );
        for (row, drawn) in cells.iter().enumerate() {
            for (column, cell) in drawn.iter().enumerate() {
                assert_eq!(
                    (cell.left(), cell.right()),
                    narrow[column],
                    "row {row}'s column {column} lines up with the head's"
                );
            }
        }
        // Every cell of a row is as tall as its tallest.
        assert_eq!(cells[1][0].size.height, cells[1][1].size.height);
    }

    #[std::prelude::v1::test]
    fn a_line_narrower_than_its_columns_wrapped_leaves_the_table_wider() {
        let cells = laid_out(40.);
        let head = edges(&cells);
        let whole = head[2].1 - head[0].0;
        assert!(
            whole > px(40.),
            "the table keeps its columns' narrowest: {whole:?}"
        );
        // Each column is as narrow as its widest word, wrapped a word to a row.
        for (column, (left, right)) in head.iter().enumerate() {
            assert!(
                *right - *left < px(120.),
                "column {column} is wrapped to its narrowest: {left:?}..{right:?}"
            );
        }
    }
}
