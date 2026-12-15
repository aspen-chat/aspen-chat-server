//! A searchable, sortable list a page at a time (`Directory.tsx`), as the users and communities
//! tabs show the deployment's. What the search field holds is sent once typing pauses; a
//! sortable heading sorts by its column, and again the other way; searching, sorting, or a new
//! page size goes back to the first page. Each page asks for one row more than it shows, to know
//! whether there is a next. The rows shown stay, faded, while the next page or order arrives.

use super::parts::{Cell, Head, TableShape, Width, read_failed, section, table};
use crate::copy_id::{self, CopyIdButton, IdThing};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::manage::labelled;
use crate::named_menu::NamedDropdownMenu as _;
use crate::theme::ActiveTokens as _;
use aspen_client_core::admin::{ColumnSort, OffsetPage, PAGE_SIZES, SEARCH_DELAY_MS, SortState};
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::net::Error;
use aspen_client_core::sync::{DirectoryQuery, Sync};
use futures::future::LocalBoxFuture;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Disableable as _, Icon as KitIcon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

/// Reads a page of a directory.
pub type Load<R> =
    Rc<dyn Fn(Sync, DirectoryQuery) -> LocalBoxFuture<'static, Result<OffsetPage<R>, Error>>>;

/// Draws a row's cell for a column.
pub type DrawCell<R> = Rc<dyn Fn(&R, &mut Window, &mut App) -> Cell>;

/// Draws the controls beside a directory's search.
type Controls = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// A column of a directory: its heading, how it is drawn, the orders it sorts by, and its cell.
pub struct Column<R> {
    pub heading: String,
    pub width: Width,
    pub numeric: bool,
    pub sort: Option<ColumnSort>,
    pub cell: DrawCell<R>,
}

/// What each row's id belongs to, and how the id is read from a row.
pub type RowId<R> = (IdThing, fn(&R) -> uuid::Uuid);

/// What a directory is: its section, what its rows are, and how its search is named.
pub struct Shape<R> {
    pub id: &'static str,
    pub title: String,
    pub search_label: String,
    /// What names each row among the others, for its element ids.
    pub row_key: fn(&R) -> String,
    /// The ID wizard's column; none without it.
    pub id_thing: Option<RowId<R>>,
    pub columns: Vec<Column<R>>,
    /// The order when no heading is chosen; the server's own when `None`.
    pub default_sort: Option<&'static str>,
}

pub struct Directory<R> {
    sync: Sync,
    shape: Shape<R>,
    load: Load<R>,
    /// More ways to narrow the list, and actions on it, drawn beside the search.
    controls: Option<Controls>,
    search: Entity<InputState>,
    /// What was last searched for, which paging keeps while the field still holds it.
    searched: String,
    sort: Option<String>,
    size: i64,
    page: i64,
    rows: Option<OffsetPage<R>>,
    loading: bool,
    error: Option<String>,
    reading: Option<Task<()>>,
    typing: Option<Task<()>>,
    _typed: Subscription,
}

impl<R: 'static> Directory<R> {
    pub fn new(
        sync: Sync,
        shape: Shape<R>,
        load: Load<R>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        let typed = cx.subscribe_in(
            &search,
            window,
            |directory: &mut Self, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let typed = input.read(cx).value().to_string();
                    directory.typed(typed, cx);
                }
            },
        );
        let sort = shape.default_sort.map(str::to_owned);
        let mut directory = Directory {
            sync,
            shape,
            load,
            controls: None,
            search,
            searched: String::new(),
            sort,
            size: PAGE_SIZES[0],
            page: 0,
            rows: None,
            loading: true,
            error: None,
            reading: None,
            typing: None,
            _typed: typed,
        };
        directory.read(cx);
        directory
    }

    pub fn set_controls(
        &mut self,
        controls: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) {
        self.controls = Some(Rc::new(controls));
    }

    /// Narrows the list another way, which starts again from the first page.
    pub fn set_load(&mut self, load: Load<R>, cx: &mut Context<Self>) {
        self.load = load;
        self.page = 0;
        self.go(cx);
    }

    /// The first row shown that `find` picks.
    pub fn row(&self, find: impl Fn(&R) -> bool) -> Option<&R> {
        self.rows.as_ref()?.rows.iter().find(|row| find(row))
    }

    /// Reads the page shown again, as after a change to its rows.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.go(cx);
    }

    /// The search follows what is typed once typing pauses, from the first page.
    fn typed(&mut self, typed: String, cx: &mut Context<Self>) {
        if typed == self.searched {
            self.typing = None;
            return;
        }
        self.typing = Some(cx.spawn(async move |directory, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SEARCH_DELAY_MS))
                .await;
            let _ = directory.update(cx, |directory, cx| {
                directory.searched = typed;
                directory.page = 0;
                directory.go(cx);
            });
        }));
    }

    /// Moves to another page or order; the rows shown stay, faded, until it arrives.
    fn go(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.read(cx);
        cx.notify();
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let query = DirectoryQuery {
            name: self.searched.clone(),
            sort: self.sort.clone(),
            offset: self.page * self.size,
            size: self.size,
        };
        let read = (self.load)(self.sync.clone(), query);
        self.reading = Some(cx.spawn(async move |directory, cx| {
            let answer = read.await;
            let _ = directory.update(cx, |directory, cx| {
                match answer {
                    Ok(page) => {
                        directory.rows = Some(page);
                        directory.error = None;
                    }
                    Err(error) => {
                        directory.error =
                            Some(failure_text(&error, directory.sync.client().base_url()))
                    }
                }
                directory.loading = false;
                directory.reading = None;
                cx.notify();
            });
        }));
    }

    fn heading(&self, at: usize, cx: &mut Context<Self>) -> Head {
        let column = &self.shape.columns[at];
        let Some(sort) = column.sort else {
            let head = Head::text(column.heading.clone(), column.width);
            return if column.numeric { head.numeric() } else { head };
        };
        let state = sort.state(self.sort.as_deref());
        let icon = match state {
            SortState::Ascending => Icon::CaretUp,
            SortState::Descending => Icon::CaretDown,
            SortState::None => Icon::CaretUpDown,
        };
        let tokens = cx.tokens();
        let button = Button::new(SharedString::from(format!("{}-sort-{at}", self.shape.id)))
            .ghost()
            .xsmall()
            .label(column.heading.clone())
            .icon(KitIcon::new(icon).xsmall())
            .when(state != SortState::None, |button| {
                button.text_color(tokens.ink)
            })
            .on_click(cx.listener(move |directory, _, _, cx| {
                directory.sort = Some(sort.pressed(directory.sort.as_deref()).to_owned());
                directory.page = 0;
                directory.go(cx);
            }));
        Head {
            label: column.heading.clone().into(),
            content: button.into_any_element(),
            numeric: column.numeric,
            width: column.width,
            sorted: match state {
                SortState::Ascending => Some(SortDirection::Ascending),
                SortState::Descending => Some(SortDirection::Descending),
                SortState::None => None,
            },
        }
    }

    fn page_size(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = tr::admin::rows_per_page();
        let current = self.size;
        let directory = cx.entity().downgrade();
        let button = Button::new(SharedString::from(format!("{}-page-size", self.shape.id)))
            .outline()
            .small()
            .label(figures::count(current))
            .icon(KitIcon::new(Icon::CaretDown).xsmall())
            .accessibility_label(label.clone())
            .named_menu(label.clone(), move |menu, _, _| {
                PAGE_SIZES.iter().fold(menu, |menu, size| {
                    let (directory, size) = (directory.clone(), *size);
                    menu.item(
                        PopupMenuItem::new(figures::count(size))
                            .checked(size == current)
                            .on_click(move |_, _, cx| {
                                let _ = directory.update(cx, |directory, cx| {
                                    directory.size = size;
                                    directory.page = 0;
                                    directory.go(cx);
                                });
                            }),
                    )
                })
            });
        h_flex()
            .gap_2()
            .child(
                div()
                    .whitespace_nowrap()
                    .text_color(cx.tokens().ink_muted)
                    .child(label),
            )
            .child(button)
            .into_any_element()
    }
}

impl<R: 'static> Render for Directory<R> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.shape.id;
        let mut heads: Vec<Head> = (0..self.shape.columns.len())
            .map(|at| self.heading(at, cx))
            .collect();
        let id_column = self.shape.id_thing.filter(|_| copy_id::on(&self.sync));
        if id_column.is_some() {
            heads.push(Head::text(tr::bots::id_column(), Width::Fixed(64.)));
        }
        let shown = self.rows.as_ref().map_or(0, |rows| rows.rows.len());
        let rows: Vec<(ElementId, Vec<Cell>)> = self
            .rows
            .as_ref()
            .map(|page| {
                page.rows
                    .iter()
                    .map(|row| {
                        let key = (self.shape.row_key)(row);
                        let mut cells: Vec<Cell> = self
                            .shape
                            .columns
                            .iter()
                            .map(|column| (column.cell)(row, window, cx))
                            .collect();
                        if let Some((thing, row_id)) = id_column {
                            cells.push(Cell::element(CopyIdButton::new(
                                SharedString::from(format!("{id}-copy-{key}")),
                                row_id(row),
                                thing,
                            )));
                        }
                        (ElementId::Name(format!("{id}-row-{key}").into()), cells)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let empty = self.rows.is_some() && shown == 0 && self.page == 0;
        let first = self.page * self.size + 1;
        let more = self.rows.as_ref().is_some_and(|rows| rows.more);
        let controls = self.controls.clone().map(|controls| controls(window, cx));
        let error = self.error.clone().map(|error| {
            let directory = cx.entity().downgrade();
            read_failed(
                id,
                error,
                move |_, cx| {
                    let _ = directory.update(cx, |directory, cx| directory.go(cx));
                },
                cx,
            )
        });
        let tokens = cx.tokens();
        section(id, self.shape.title.clone(), None, cx)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_end()
                    .gap_3()
                    .child(
                        div().w_full().max_w(px(384.)).child(labelled(
                            self.shape.search_label.clone().into(),
                            Input::new(&self.search)
                                .prefix(KitIcon::new(Icon::MagnifyingGlass).small())
                                .aria_label(self.shape.search_label.clone()),
                        )),
                    )
                    .children(controls),
            )
            .children(error)
            .map(|section| {
                if empty {
                    section.child(super::parts::note(
                        SharedString::from(format!("{id}-none")),
                        tr::admin::no_matches(),
                        cx,
                    ))
                } else {
                    section.child(table(
                        TableShape {
                            id: SharedString::from(format!("{id}-table")),
                            label: self.shape.title.clone(),
                            heads,
                            dimmed: self.loading && self.rows.is_some(),
                            skeleton_rows: if self.rows.is_none() && self.error.is_none() {
                                5
                            } else {
                                0
                            },
                        },
                        rows,
                        cx,
                    ))
                }
            })
            .child(
                div()
                    .flex_row_dir(cx)
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .child(self.page_size(cx))
                    .when(shown > 0, |line| {
                        let said = tr::admin::rows_shown(
                            figures::count(first),
                            figures::count(first + shown as i64 - 1),
                        );
                        line.child(
                            crate::spoken::said(SharedString::from(format!("{id}-shown")), said)
                                .text_color(tokens.ink_muted),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_row_dir(cx)
                            .gap_2()
                            .child(
                                Button::new(SharedString::from(format!("{id}-previous")))
                                    .outline()
                                    .small()
                                    .label(tr::admin::previous_page())
                                    .disabled(self.page == 0 || self.loading)
                                    .on_click(cx.listener(|directory, _, _, cx| {
                                        directory.page = (directory.page - 1).max(0);
                                        directory.go(cx);
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("{id}-next")))
                                    .outline()
                                    .small()
                                    .label(tr::admin::next_page())
                                    .disabled(!more || self.loading)
                                    .on_click(cx.listener(|directory, _, _, cx| {
                                        directory.page += 1;
                                        directory.go(cx);
                                    })),
                            ),
                    ),
            )
    }
}
