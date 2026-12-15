//! What the dashboard's tabs share (`AdminDashboard.tsx`, `FleetHealth.tsx`, `useAdminRead.ts`):
//! a section drawn as a plane under its heading, the alert of a read that failed with a way to
//! read again, a read the tab holds while it shows it, and tables.

use crate::failure::failure_text;
use crate::sideways::Sideways;
use crate::spoken;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Error;
use aspen_client_core::sync::{CursorPage, Sync};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::future::Future;
use std::rc::Rc;

/// A section of a tab, drawn as a plane: its heading, a line of help under it, and what it holds,
/// added by the caller (`Section`).
pub fn section(id: &str, title: String, hint: Option<String>, cx: &App) -> Stateful<Div> {
    let tokens = cx.tokens();
    v_flex()
        .id(SharedString::from(id.to_owned()))
        .role(Role::Region)
        .aria_label(title.clone())
        .gap_3()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(tokens.line)
        .bg(tokens.surface_raised)
        .child(
            v_flex()
                .child(
                    spoken::heading(SharedString::from(format!("{id}-heading")), 2, title)
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .test_support(),
                )
                .children(hint.map(|hint| {
                    spoken::said(SharedString::from(format!("{id}-hint")), hint)
                        .text_sm()
                        .text_color(tokens.ink_muted)
                        .test_support()
                })),
        )
}

/// A muted line a screen reader reads.
pub fn note(id: impl Into<SharedString>, text: String, cx: &App) -> AnyElement {
    spoken::said(id.into(), text)
        .text_sm()
        .text_color(cx.tokens().ink_muted)
        .test_support()
        .into_any_element()
}

/// Says a read failed, as the server put it, with a button that reads again (`ReadFailed`).
pub fn read_failed(
    id: &str,
    error: String,
    retry: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let said = tr::admin::load_failed(error);
    h_flex()
        .id(SharedString::from(format!("{id}-failed")))
        .test_support()
        .role(Role::Alert)
        .aria_label(said.clone())
        .flex_wrap()
        .gap_2()
        .text_sm()
        .text_color(cx.tokens().danger)
        .child(said)
        .child(
            Button::new(SharedString::from(format!("{id}-retry")))
                .link()
                .small()
                .label(tr::admin::retry())
                .on_click(move |_, window, cx| retry(window, cx)),
        )
        .into_any_element()
}

/// One of the dashboard's reads, held where it is shown (`useAdminRead`): the deployment's answer
/// of the moment rather than records the store keeps.
pub struct Read<T> {
    /// The last answer, kept while the next is on its way.
    pub data: Option<T>,
    /// Why the last read failed; `None` once one succeeds.
    pub error: Option<String>,
    /// When the last answer arrived, on the deployment's clock in milliseconds since the epoch,
    /// for "how long ago".
    pub at_ms: i64,
    reading: Option<Task<()>>,
}

impl<T> Default for Read<T> {
    fn default() -> Self {
        Read {
            data: None,
            error: None,
            at_ms: 0,
            reading: None,
        }
    }
}

impl<T: 'static> Read<T> {
    /// Reads again with `load`. `this` reaches this read in view `V`, where the answer lands. A
    /// read still on its way is dropped, so an older answer never lands over a newer one.
    pub fn start<V: 'static>(
        &mut self,
        cx: &mut Context<V>,
        sync: &Sync,
        this: fn(&mut V) -> &mut Read<T>,
        load: impl Future<Output = Result<T, Error>> + 'static,
    ) {
        let sync = sync.clone();
        let task = cx.spawn(async move |view, cx| {
            let answer = load.await;
            let _ = view.update(cx, |view, cx| {
                let read = this(view);
                match answer {
                    Ok(data) => {
                        read.data = Some(data);
                        read.error = None;
                        read.at_ms = sync.client().server_now_ms();
                    }
                    Err(error) => read.error = Some(failure_text(&error, sync.client().base_url())),
                }
                read.reading = None;
                cx.notify();
            });
        });
        self.reading = Some(task);
    }
}

/// A log read a page at a time by cursor (`useCursorLog`): the first page when made, and the
/// next on [`CursorLog::more`], asked for by the cursor the page before answered with.
pub struct CursorLog<T> {
    /// The entries read so far, in the deployment's order.
    pub entries: Vec<T>,
    /// The cursor of the page after those read; `None` when the deployment said there is none.
    next: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    reading: Option<Task<()>>,
}

/// Reads the page of a log a cursor asks for, or its first.
pub type LoadPage<T> = std::rc::Rc<
    dyn Fn(
        Option<String>,
    ) -> futures::future::LocalBoxFuture<'static, Result<CursorPage<T>, Error>>,
>;

impl<T> Default for CursorLog<T> {
    fn default() -> Self {
        CursorLog {
            entries: Vec::new(),
            next: None,
            loading: true,
            error: None,
            reading: None,
        }
    }
}

impl<T: 'static> CursorLog<T> {
    /// Whether a page follows those read: the last answer carried a cursor, never judged by how
    /// many a page held.
    pub fn has_more(&self) -> bool {
        self.next.is_some()
    }

    /// Reads the log again from its first page.
    pub fn reload<V: 'static>(
        &mut self,
        cx: &mut Context<V>,
        sync: &Sync,
        this: fn(&mut V) -> &mut CursorLog<T>,
        load: &LoadPage<T>,
    ) {
        self.read(None, cx, sync, this, load);
    }

    /// Reads the page after those read, or the same page again after it failed.
    pub fn more<V: 'static>(
        &mut self,
        cx: &mut Context<V>,
        sync: &Sync,
        this: fn(&mut V) -> &mut CursorLog<T>,
        load: &LoadPage<T>,
    ) {
        if let Some(next) = self.next.clone() {
            self.read(Some(next), cx, sync, this, load);
        }
    }

    fn read<V: 'static>(
        &mut self,
        cursor: Option<String>,
        cx: &mut Context<V>,
        sync: &Sync,
        this: fn(&mut V) -> &mut CursorLog<T>,
        load: &LoadPage<T>,
    ) {
        self.loading = true;
        let first = cursor.is_none();
        let page = load(cursor);
        let base_url = sync.client().base_url().to_owned();
        self.reading = Some(cx.spawn(async move |view, cx| {
            let answer = page.await;
            let _ = view.update(cx, |view, cx| {
                let log = this(view);
                match answer {
                    Ok(page) => {
                        if first {
                            log.entries = page.data;
                        } else {
                            log.entries.extend(page.data);
                        }
                        log.next = page.next_cursor;
                        log.error = None;
                    }
                    Err(error) => log.error = Some(failure_text(&error, &base_url)),
                }
                log.loading = false;
                log.reading = None;
                cx.notify();
            });
        }));
    }
}

/// How wide a column is drawn: a fixed width, or a share of what the fixed ones leave.
#[derive(Clone, Copy, Debug)]
pub enum Width {
    Fixed(f32),
    Share(f32),
}

impl Width {
    /// The narrowest the column is drawn, which sets how wide the table must be before it
    /// scrolls sideways.
    fn least(self) -> f32 {
        match self {
            Width::Fixed(width) => width,
            Width::Share(share) => 120. * share,
        }
    }
}

/// A column's heading: what it shows (its name, or a button that sorts by it), the name a
/// screen reader gives its cells, and how it is drawn.
pub struct Head {
    pub label: SharedString,
    pub content: AnyElement,
    pub numeric: bool,
    pub width: Width,
    /// Which way the table is sorted by this column; `None` while it is not.
    pub sorted: Option<SortDirection>,
}

impl Head {
    pub fn text(label: impl Into<SharedString>, width: Width) -> Head {
        let label = label.into();
        Head {
            content: label.clone().into_any_element(),
            label,
            numeric: false,
            width,
            sorted: None,
        }
    }

    /// A column of figures, set against its end and in figures of one width.
    pub fn numeric(mut self) -> Head {
        self.numeric = true;
        self
    }
}

/// A cell: what it draws, and its text for a screen reader when it is only text (an element of
/// its own, a button or a name, is read as itself).
pub struct Cell {
    content: AnyElement,
    label: Option<SharedString>,
}

impl Cell {
    pub fn text(text: impl Into<SharedString>) -> Cell {
        let text = text.into();
        Cell {
            content: text.clone().into_any_element(),
            label: Some(text),
        }
    }

    pub fn element(content: impl IntoElement) -> Cell {
        Cell {
            content: content.into_any_element(),
            label: None,
        }
    }

    /// An element read as `label`, which says what it shows better than its parts do.
    pub fn labelled(content: impl IntoElement, label: impl Into<SharedString>) -> Cell {
        Cell {
            content: content.into_any_element(),
            label: Some(label.into()),
        }
    }
}

/// What a table holds besides its rows.
pub struct TableShape {
    pub id: SharedString,
    pub label: String,
    pub heads: Vec<Head>,
    /// Drawn faded, as while the next page loads.
    pub dimmed: bool,
    /// Rows of skeleton after the rest, while the first of them are on their way.
    pub skeleton_rows: usize,
}

fn styled_cell(cell: Div, width: Width, numeric: bool, cx: &App) -> Div {
    let cell = cell.px_3().py_2().min_w_0();
    let cell = match width {
        Width::Fixed(width) => cell.w(px(width)).flex_none(),
        Width::Share(share) => {
            let mut cell = cell.flex_basis(px(0.));
            cell.style().flex_grow = Some(share);
            cell.style().flex_shrink = Some(1.);
            cell
        }
    };
    if numeric {
        cell.text_end(cx).flex().flex_row_dir(cx).justify_flex_end()
    } else {
        cell.text_start(cx)
    }
}

/// A table of `rows` (`Table`), each a cell per heading. It scrolls sideways in itself where it
/// does not fit, reached by Tab to scroll by keys, and names its rows and columns to assistive
/// technology as a table does.
pub fn table(shape: TableShape, rows: Vec<(ElementId, Vec<Cell>)>, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let TableShape {
        id,
        label,
        heads,
        dimmed,
        skeleton_rows,
    } = shape;
    let least: f32 = heads.iter().map(|head| head.width.least()).sum();
    let columns = heads.len();
    let shapes: Rc<Vec<(Width, bool, SharedString)>> = Rc::new(
        heads
            .iter()
            .map(|head| (head.width, head.numeric, head.label.clone()))
            .collect(),
    );
    let total = rows.len() + 1;
    let header = div()
        .id(SharedString::from(format!("{id}-head")))
        .role(Role::Row)
        .aria_row_index(0)
        .flex_row_dir(cx)
        .border_b_1()
        .border_color(tokens.line)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(tokens.ink_muted)
        .children(heads.into_iter().enumerate().map(|(at, head)| {
            let cell = styled_cell(div(), head.width, head.numeric, cx);
            cell.id(SharedString::from(format!("{id}-heading-{at}")))
                .role(Role::ColumnHeader)
                .aria_column_index(at)
                .aria_label(head.label)
                .aria_sort(head.sorted)
                .whitespace_nowrap()
                .child(head.content)
        }));
    let body = rows.into_iter().enumerate().map(|(at, (key, cells))| {
        let shapes = shapes.clone();
        div()
            .id(key)
            .role(Role::Row)
            .aria_row_index(at + 1)
            .flex_row_dir(cx)
            .border_b_1()
            .border_color(tokens.line)
            .children(cells.into_iter().enumerate().map(move |(column, cell)| {
                let (width, numeric, _) = shapes[column].clone();
                styled_cell(div(), width, numeric, cx)
                    .id(column)
                    .role(Role::Cell)
                    .aria_column_index(column)
                    .when_some(cell.label, |drawn, label| drawn.aria_label(label))
                    .when(numeric, |cell| cell.whitespace_nowrap())
                    .child(cell.content)
            }))
    });
    let skeleton = (0..skeleton_rows).map(|row| {
        let shapes = shapes.clone();
        div()
            .flex_row_dir(cx)
            .children((0..columns).map(move |column| {
                let (width, numeric, _) = shapes[column].clone();
                styled_cell(div(), width, numeric, cx).py(px(10.)).child(
                    Skeleton::new().h(px(14.)).w(relative(if numeric {
                        0.5
                    } else if (row + column) % 2 == 0 {
                        0.75
                    } else {
                        0.6
                    })),
                )
            }))
    });
    Sideways::new(SharedString::from(format!("{id}-scroll")))
        .role(Role::Group)
        .aria_label(label.clone())
        .rounded_lg()
        .border_1()
        .border_color(tokens.line)
        .bg(tokens.surface_raised)
        .when(dimmed, |table| table.opacity(0.5))
        .child(
            v_flex()
                .id(id)
                .role(Role::Table)
                .aria_label(label)
                .aria_row_count(total)
                .aria_column_count(columns)
                .min_w(px(least))
                .w_full()
                .text_sm()
                .child(header)
                .children(body)
                .children(skeleton),
        )
        .into_any_element()
}
