//! The categories people report in (`ReportCategories.tsx`), for holders of Manage report
//! categories: the built-in ones, which may be hidden and shown again (Other excepted), and the
//! deployment's own, which may also be renamed, described, and put in order, and to which more
//! may be added. A hidden category is no longer offered; reports made in it keep it.

use super::parts::{read_failed, section};
use crate::edit_profile::within;
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::layout::IconButton as _;
use crate::manage::{failed, hint, labelled};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::admin::moved;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Error;
use aspen_client_core::sync::Sync;
use aspen_wire::ReportCategoryId;
use aspen_wire::message_enum::ReportCategory;
use aspen_wire::message_enum::request::{ReportCategoryCreateRequest, ReportCategoryUpdateRequest};
use aspen_wire::report::BuiltinCategory;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::future::Future;

const ID: &str = "admin-report-categories";

/// A category's name and description, as typed.
struct Fields {
    name: Entity<InputState>,
    description: Entity<InputState>,
    _events: [Subscription; 2],
}

impl Fields {
    fn new(
        name: &str,
        description: &str,
        sync: &Sync,
        window: &mut Window,
        cx: &mut Context<ReportCategories>,
    ) -> Fields {
        let limits = sync.client().known_limits();
        let field = |value: &str, window: &mut Window, cx: &mut Context<ReportCategories>| {
            let value = value.to_owned();
            cx.new(|cx| {
                let mut input = InputState::new(window, cx);
                input.set_value(value, window, cx);
                input
            })
        };
        let name = field(name, window, cx);
        let description = field(description, window, cx);
        let held_to = |max: Option<u32>| {
            move |_: &mut ReportCategories,
                  input: &Entity<InputState>,
                  event: &InputEvent,
                  window: &mut Window,
                  cx: &mut Context<ReportCategories>| {
                if matches!(event, InputEvent::Change)
                    && let Some(cut) = within(&input.read(cx).value(), max)
                {
                    input.update(cx, |input, cx| input.set_value(cut, window, cx));
                }
                cx.notify();
            }
        };
        let events = [
            cx.subscribe_in(
                &name,
                window,
                held_to(
                    limits
                        .as_ref()
                        .map(|limits| limits.report_category_name_chars),
                ),
            ),
            cx.subscribe_in(
                &description,
                window,
                held_to(
                    limits
                        .as_ref()
                        .map(|limits| limits.report_category_description_chars),
                ),
            ),
        ];
        Fields {
            name,
            description,
            _events: events,
        }
    }

    /// The name and description typed, trimmed; a blank description is none.
    fn values(&self, cx: &App) -> (String, Option<String>) {
        let name = self.name.read(cx).value().trim().to_owned();
        let description = self.description.read(cx).value().trim().to_owned();
        (name, (!description.is_empty()).then_some(description))
    }

    fn draw(&self, id: &str, cx: &App) -> Div {
        v_flex()
            .gap_2()
            .child(labelled(
                tr::reports::name_label().into(),
                Input::new(&self.name)
                    .id(SharedString::from(format!("{id}-name")))
                    .aria_label(tr::reports::name_label()),
            ))
            .child(
                labelled(
                    tr::reports::description_label().into(),
                    Input::new(&self.description)
                        .id(SharedString::from(format!("{id}-description")))
                        .aria_label(tr::reports::description_label()),
                )
                .child(hint(tr::reports::description_hint(), cx).text_xs()),
            )
    }
}

pub struct ReportCategories {
    sync: Sync,
    categories: Option<Vec<ReportCategory>>,
    read_error: Option<String>,
    /// Why the last change was refused.
    error: Option<String>,
    /// The category being edited, and its fields.
    editing: Option<(ReportCategoryId, Fields)>,
    adding: Fields,
    add_pending: bool,
    add_error: Option<String>,
    _read: Option<Task<()>>,
}

impl ReportCategories {
    pub fn new(sync: Sync, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let adding = Fields::new("", "", &sync, window, cx);
        let mut categories = ReportCategories {
            sync,
            categories: None,
            read_error: None,
            error: None,
            editing: None,
            adding,
            add_pending: false,
            add_error: None,
            _read: None,
        };
        categories.reload(cx);
        categories
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self._read = Some(cx.spawn(async move |view, cx| {
            let read = sync.all_report_categories().await;
            let _ = view.update(cx, |view, cx| {
                match read {
                    Ok(categories) => {
                        view.categories = Some(categories);
                        view.read_error = None;
                    }
                    Err(error) => {
                        view.read_error = Some(failure_text(&error, view.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Runs a change, then reads the list again, or says why it was refused.
    fn run<F>(&mut self, change: impl FnOnce(Sync) -> F, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<(), Error>> + 'static,
    {
        self.error = None;
        let work = change(self.sync.clone());
        cx.spawn(async move |view, cx| {
            let done = work.await;
            let _ = view.update(cx, |view, cx| {
                match done {
                    Ok(()) => view.reload(cx),
                    Err(error) => {
                        view.error = Some(failure_text(&error, view.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The deployment's own categories, in their order.
    fn own(&self) -> Vec<ReportCategoryId> {
        self.categories
            .iter()
            .flatten()
            .filter(|category| category.builtin.is_none())
            .map(|category| category.id)
            .collect()
    }

    fn set_hidden(&mut self, category: ReportCategoryId, hidden: bool, cx: &mut Context<Self>) {
        let request = ReportCategoryUpdateRequest {
            hidden: Some(hidden),
            ..Default::default()
        };
        self.run(
            move |sync| async move {
                sync.update_report_category(category, &request).await?;
                Ok(())
            },
            cx,
        );
    }

    fn move_by(&mut self, category: ReportCategoryId, by: isize, cx: &mut Context<Self>) {
        let Some(order) = moved(&self.own(), category, by) else {
            return;
        };
        self.run(
            move |sync| async move { sync.order_report_categories(order).await },
            cx,
        );
    }

    fn edit(&mut self, category: &ReportCategory, window: &mut Window, cx: &mut Context<Self>) {
        let fields = Fields::new(
            &category.name,
            category.description.as_deref().unwrap_or_default(),
            &self.sync,
            window,
            cx,
        );
        self.editing = Some((category.id, fields));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some((category, fields)) = self.editing.take() else {
            return;
        };
        let (name, description) = fields.values(cx);
        if name.is_empty() {
            self.editing = Some((category, fields));
            return;
        }
        let request = ReportCategoryUpdateRequest {
            name: Some(name),
            description: Some(description),
            ..Default::default()
        };
        self.run(
            move |sync| async move {
                sync.update_report_category(category, &request).await?;
                Ok(())
            },
            cx,
        );
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (name, description) = self.adding.values(cx);
        if name.is_empty() || self.add_pending {
            return;
        }
        self.add_pending = true;
        self.add_error = None;
        let sync = self.sync.clone();
        let request = ReportCategoryCreateRequest { name, description };
        cx.spawn_in(window, async move |view, cx| {
            let done = sync.create_report_category(&request).await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.add_pending = false;
                match done {
                    Ok(_) => {
                        for input in [&view.adding.name, &view.adding.description] {
                            input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        view.reload(cx);
                    }
                    Err(error) => {
                        view.add_error = Some(failure_text(&error, view.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// One category: its name and what it covers, marked built-in or hidden, and what may be done
    /// with it; or its fields while it is edited.
    fn row(
        &self,
        category: &ReportCategory,
        place: Option<usize>,
        own: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let id = category.id;
        if let Some((_, fields)) = self.editing.as_ref().filter(|(editing, _)| *editing == id) {
            return v_flex()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(tokens.line)
                .child(fields.draw(&format!("category-edit-{id}"), cx))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new(SharedString::from(format!("category-cancel-{id}")))
                                .ghost()
                                .small()
                                .label(tr::cancel())
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.editing = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("category-save-{id}")))
                                .primary()
                                .small()
                                .label(tr::reports::save())
                                .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
                        ),
                )
                .into_any_element();
        }
        let mark = |text: String| {
            div()
                .px_1p5()
                .rounded_sm()
                .border_1()
                .border_color(tokens.line)
                .text_xs()
                .text_color(tokens.ink_muted)
                .child(text)
        };
        let name = category.name.clone();
        let arrow = |up: bool, cx: &mut Context<Self>| {
            let label = if up {
                tr::reports::move_up(&name)
            } else {
                tr::reports::move_down(&name)
            };
            let at_end = match place {
                Some(place) if up => place == 0,
                Some(place) => place + 1 == own,
                None => true,
            };
            Button::new(SharedString::from(format!(
                "category-{}-{id}",
                if up { "up" } else { "down" }
            )))
            .ghost()
            .around(if up { Icon::ArrowUp } else { Icon::ArrowDown }, 14., 4.)
            .tooltip(label.clone())
            .accessibility_label(label)
            .disabled(at_end)
            .on_click(
                cx.listener(move |view, _, _, cx| view.move_by(id, if up { -1 } else { 1 }, cx)),
            )
        };
        let own_controls = place.is_some().then(|| {
            let edit_label = tr::reports::edit_label(&name);
            let editing = category.clone();
            h_flex()
                .gap_1()
                .child(arrow(true, cx))
                .child(arrow(false, cx))
                .child(
                    Button::new(SharedString::from(format!("category-edit-{id}")))
                        .outline()
                        .small()
                        .label(tr::reports::edit())
                        .accessibility_label(edit_label)
                        .on_click(
                            cx.listener(move |view, _, window, cx| view.edit(&editing, window, cx)),
                        ),
                )
        });
        let hidden = category.hidden;
        let toggle = (category.builtin != Some(BuiltinCategory::Other)).then(|| {
            let (label, said) = if hidden {
                (tr::reports::show(), tr::reports::show_label(&name))
            } else {
                (tr::reports::hide(), tr::reports::hide_label(&name))
            };
            Button::new(SharedString::from(format!("category-hidden-{id}")))
                .outline()
                .small()
                .label(label)
                .accessibility_label(said)
                .on_click(cx.listener(move |view, _, _, cx| view.set_hidden(id, !hidden, cx)))
        });
        h_flex()
            .id(SharedString::from(format!("category-{id}")))
            .role(Role::ListItem)
            .flex_wrap()
            .items_start()
            .gap_3()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(tokens.line)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(200.))
                    .gap_0p5()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(hidden, |name| name.text_color(tokens.ink_muted))
                                    .child(category.name.clone()),
                            )
                            .when(category.builtin.is_some(), |line| {
                                line.child(mark(tr::reports::built_in()))
                            })
                            .when(hidden, |line| line.child(mark(tr::reports::hidden()))),
                    )
                    .children(
                        category
                            .description
                            .clone()
                            .map(|description| hint(description, cx)),
                    ),
            )
            .child(h_flex().gap_1().children(own_controls).children(toggle))
            .into_any_element()
    }
}

impl Render for ReportCategories {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let own = self.own();
        let failure = self.read_error.clone().map(|error| {
            let view = cx.entity().downgrade();
            read_failed(
                ID,
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(cx));
                },
                cx,
            )
        });
        let categories = self.categories.clone();
        let list = match categories {
            None if self.read_error.is_none() => Some(
                waiting::blocks(
                    "admin-report-categories-loading",
                    tr::reports::categories_loading(),
                    &[40., 40., 40.],
                )
                .into_any_element(),
            ),
            None => None,
            Some(categories) => Some(
                v_flex()
                    .id("admin-report-categories-list")
                    .role(Role::List)
                    .aria_label(tr::reports::categories_title())
                    .gap_2()
                    .children(categories.iter().map(|category| {
                        let place = own.iter().position(|id| *id == category.id);
                        self.row(category, place, own.len(), cx)
                    }))
                    .into_any_element(),
            ),
        };
        let add = v_flex()
            .id("admin-report-categories-add")
            .role(Role::Form)
            .aria_label(tr::reports::add_category())
            .gap_2()
            .pt_3()
            .border_t_1()
            .border_color(cx.tokens().line)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr::reports::add_category()),
            )
            .child(self.adding.draw("category-add", cx))
            .children(failed("category-add-failed", self.add_error.clone(), cx))
            .child(
                h_flex().child(
                    Button::new("category-add")
                        .primary()
                        .small()
                        .label(tr::reports::add())
                        .disabled(self.add_pending || self.adding.values(cx).0.is_empty())
                        .on_click(cx.listener(|view, _, window, cx| view.add(window, cx))),
                ),
            );
        section(
            ID,
            tr::reports::categories_title(),
            Some(tr::reports::categories_hint()),
            cx,
        )
        .children(failure)
        .children(list)
        .children(failed("category-failed", self.error.clone(), cx))
        .child(add)
    }
}
