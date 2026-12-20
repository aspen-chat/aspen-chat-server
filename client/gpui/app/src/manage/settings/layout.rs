//! Community settings' Layout (`LayoutPanel.tsx`): a community's channels and categories as one
//! list to arrange, the top level's channels and then each category with its own. Dragging a row,
//! or Alt with an arrow on a focused row, moves it as [`plan_move`] says and saves the new
//! arrangement at once. Holders of Manage channels move, rename, and delete channels; holders of
//! Manage categories do the same to categories and make new ones.

use crate::dialogs::Enter;
use crate::failure::failure_text;
use crate::home::DragGhost;
use crate::home::rows::{RowKey, Rows, drag_handle, row_key};
use crate::icons::Icon;
use crate::layout::{FINGER_BUTTON, touch_only};
use crate::manage::add::CreateCategory;
use crate::manage::{failed, hint, open, open_confirm, open_name_form};
use crate::motion::Glides;
use crate::theme::ActiveTokens as _;
use aspen_client_core::channel_list::{GlyphKind, glyph_kind, group_channels};
use aspen_client_core::i18n::tr;
use aspen_client_core::layout_order::{LayoutMove, LayoutRow, layout_rows, plan_move};
use aspen_client_core::reorder::{Side, Step};
use aspen_client_core::sync::Sync;
use aspen_wire::channel::ChannelType;
use aspen_wire::permissions::Permissions;
use aspen_wire::{CategoryId, ChannelId, CommunityId};
use futures::FutureExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// A row of the list being dragged.
#[derive(Clone)]
struct LayoutDrag {
    row: LayoutRow,
    label: SharedString,
}

/// What the list shows of a row.
struct Shown {
    row: LayoutRow,
    name: String,
    ty: Option<ChannelType>,
}

fn row_key_of(row: LayoutRow) -> String {
    match row {
        LayoutRow::TopLevel => "layout-top".to_owned(),
        LayoutRow::Category(category) => format!("layout-category-{}", category.0),
        LayoutRow::Channel { channel, .. } => format!("layout-channel-{}", channel.0),
    }
}

pub struct Layout {
    sync: Sync,
    community: CommunityId,
    error: Option<String>,
    /// Where the row dragged would land, while it is over the list.
    drop_at: Option<(LayoutRow, Side)>,
    rows: Rows,
    /// The rows, which glide to new places as the layout's order changes.
    glides: Glides,
}

impl Layout {
    pub fn new(sync: Sync, community: CommunityId) -> Self {
        Layout {
            sync,
            community,
            error: None,
            drop_at: None,
            rows: Rows::default(),
            glides: Glides::default(),
        }
    }

    fn shown(&self) -> Vec<Shown> {
        let store = self.sync.store();
        let channels = store.channels(self.community);
        let categories = store.categories(self.community);
        let grouped = group_channels(&channels, &categories);
        let top: Vec<ChannelId> = grouped.top_level.iter().map(|c| c.id).collect();
        let inside: Vec<(CategoryId, Vec<ChannelId>)> = grouped
            .categories
            .iter()
            .map(|(category, channels)| (category.id, channels.iter().map(|c| c.id).collect()))
            .collect();
        layout_rows(&top, &inside)
            .into_iter()
            .map(|row| {
                let (name, ty) = match row {
                    LayoutRow::TopLevel => (tr::channel_layout::top_level(), None),
                    LayoutRow::Category(category) => (
                        store
                            .category(category)
                            .map(|c| c.name.clone())
                            .unwrap_or_default(),
                        None,
                    ),
                    LayoutRow::Channel { channel, .. } => store
                        .channel(channel)
                        .map(|c| (c.name.clone(), Some(c.ty)))
                        .unwrap_or_default(),
                };
                Shown { row, name, ty }
            })
            .collect()
    }

    /// Whether the caller may move, rename, and delete `row`.
    fn manages(&self, row: LayoutRow) -> bool {
        let access = self.sync.store().access(self.community);
        let has = |p| access.as_ref().is_some_and(|access| access.has(p));
        match row {
            LayoutRow::TopLevel => false,
            LayoutRow::Category(_) => has(Permissions::MANAGE_CATEGORIES),
            LayoutRow::Channel { .. } => has(Permissions::MANAGE_CHANNELS),
        }
    }

    /// What dropping `dragged` at `side` of `target` would change, where the caller may move
    /// it; `None` where the drop is refused.
    fn plan(&self, dragged: LayoutRow, target: LayoutRow, side: Side) -> Option<LayoutMove> {
        if !self.manages(dragged) {
            return None;
        }
        let rows: Vec<LayoutRow> = self.shown().into_iter().map(|s| s.row).collect();
        plan_move(&rows, dragged, target, side)
    }

    /// Moves `dragged` to `side` of `target`; whether that asked for a change.
    fn drop_row(
        &mut self,
        dragged: LayoutRow,
        target: LayoutRow,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(planned) = self.plan(dragged, target, side) else {
            return false;
        };
        self.error = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |layout, cx| {
            let saved = match planned {
                LayoutMove::Channels {
                    parent_category,
                    order,
                } => sync.arrange_channels(&order, parent_category).await,
                LayoutMove::Categories(order) => sync.arrange_categories(&order).await,
            };
            if let Err(error) = saved {
                let _ = layout.update(cx, |layout, cx| {
                    layout.error = Some(failure_text(&error, layout.sync.client().base_url()));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
        true
    }

    /// Moves the focused row one place: a channel past the row beside it, into the group there
    /// when that is a heading; a category past the category beside it. Whether it moved.
    fn step(
        &mut self,
        row: LayoutRow,
        step: Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let rows: Vec<LayoutRow> = self.shown().into_iter().map(|s| s.row).collect();
        let Some(at) = rows.iter().position(|r| *r == row) else {
            return false;
        };
        let target = match (row, step) {
            (LayoutRow::Channel { .. }, Step::Up) => {
                at.checked_sub(1).map(|before| (rows[before], Side::Before))
            }
            (LayoutRow::Channel { .. }, Step::Down) => {
                rows.get(at + 1).map(|after| (*after, Side::After))
            }
            (LayoutRow::Category(_), Step::Up) => rows[..at]
                .iter()
                .rev()
                .find(|r| matches!(r, LayoutRow::Category(_)))
                .map(|before| (*before, Side::Before)),
            (LayoutRow::Category(_), Step::Down) => {
                let mut later = rows[at + 1..]
                    .iter()
                    .filter(|r| matches!(r, LayoutRow::Category(_)));
                match (later.next(), later.next()) {
                    (Some(_), Some(beyond)) => Some((*beyond, Side::Before)),
                    (Some(_), None) => rows.last().map(|last| (*last, Side::After)),
                    (None, _) => None,
                }
            }
            (LayoutRow::TopLevel, _) => None,
        };
        let Some((target, side)) = target else {
            return false;
        };
        self.drop_row(row, target, side, window, cx)
    }

    fn key_down(
        &mut self,
        keys: &[(String, LayoutRow)],
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(focused) = self.rows.focused(window) else {
            return;
        };
        let Some(at) = keys.iter().position(|(key, _)| *key == focused) else {
            return;
        };
        let carrying = self.rows.carrying(window);
        match row_key(&event.keystroke, at, keys.len(), carrying) {
            Some(RowKey::Focus(to)) => self.rows.focus(&keys[to].0, window, cx),
            Some(RowKey::Move(step)) => {
                if self.step(keys[at].1, step, window, cx) {
                    self.rows.moved(step, cx);
                }
            }
            Some(RowKey::PutDown) => self.rows.put_down(cx),
            None => return,
        }
        cx.stop_propagation();
    }

    fn row_buttons(&self, shown: &Shown) -> Vec<AnyElement> {
        let sync = self.sync.clone();
        let name = shown.name.clone();
        match shown.row {
            LayoutRow::TopLevel => Vec::new(),
            LayoutRow::Category(category) => {
                let (rename_sync, delete_sync) = (sync.clone(), sync);
                let (renamed, deleted) = (name.clone(), name.clone());
                vec![
                    row_button(
                        format!("layout-rename-{}", category.0),
                        tr::channel_layout::rename_category(&name),
                        Icon::PencilSimple,
                        move |window, cx| {
                            open_name_form(
                                &rename_sync,
                                tr::channel_layout::rename_category(&renamed).into(),
                                tr::category_name_label().into(),
                                tr::channel_actions::save().into(),
                                renamed.clone(),
                                Rc::new(move |sync: Sync, name| {
                                    async move { sync.rename_category(category, name).await }
                                        .boxed_local()
                                }),
                                window,
                                cx,
                            )
                        },
                    ),
                    row_button(
                        format!("layout-delete-{}", category.0),
                        tr::channel_layout::delete_category(&name),
                        Icon::Trash,
                        move |window, cx| {
                            open_confirm(
                                &delete_sync,
                                tr::channel_layout::delete_category_heading(&deleted).into(),
                                tr::channel_layout::delete_category_hint().into(),
                                tr::channel_layout::confirm_delete_category().into(),
                                Some(tr::deleting().into()),
                                Rc::new(move |sync: Sync, ()| {
                                    async move { sync.delete_category(category).await }
                                        .boxed_local()
                                }),
                                window,
                                cx,
                            )
                        },
                    ),
                ]
            }
            LayoutRow::Channel { channel, .. } => {
                let ty = shown.ty;
                let (rename_sync, delete_sync) = (sync.clone(), sync);
                let (renamed, deleted) = (name.clone(), name.clone());
                vec![
                    row_button(
                        format!("layout-rename-{}", channel.0),
                        tr::channel_layout::rename_channel(&name),
                        Icon::PencilSimple,
                        move |window, cx| {
                            open_name_form(
                                &rename_sync,
                                tr::channel_actions::rename_heading(&renamed).into(),
                                tr::channel_actions::name_label().into(),
                                tr::channel_actions::save().into(),
                                renamed.clone(),
                                Rc::new(move |sync: Sync, name| {
                                    async move { sync.rename_channel(channel, name).await }
                                        .boxed_local()
                                }),
                                window,
                                cx,
                            )
                        },
                    ),
                    row_button(
                        format!("layout-delete-{}", channel.0),
                        tr::channel_layout::delete_channel(&name),
                        Icon::Trash,
                        move |window, cx| {
                            let hint = match ty {
                                Some(ChannelType::Voice) => {
                                    tr::channel_actions::delete_voice_hint()
                                }
                                Some(ChannelType::Plugin) => {
                                    tr::channel_actions::delete_unknown_plugin_hint()
                                }
                                Some(
                                    ChannelType::Text
                                    | ChannelType::Thread
                                    | ChannelType::Dm
                                    | ChannelType::GroupDm
                                    | ChannelType::Unrecognized,
                                )
                                | None => tr::channel_actions::delete_hint(),
                            };
                            open_confirm(
                                &delete_sync,
                                tr::channel_actions::delete_heading(&deleted).into(),
                                hint.into(),
                                tr::channel_actions::confirm_delete().into(),
                                Some(tr::deleting().into()),
                                Rc::new(move |sync: Sync, ()| {
                                    async move { sync.delete_channel(channel).await }.boxed_local()
                                }),
                                window,
                                cx,
                            )
                        },
                    ),
                ]
            }
        }
    }
}

fn row_button(
    id: String,
    label: String,
    icon: Icon,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    Button::new(SharedString::from(id))
        .ghost()
        .xsmall()
        .when(touch_only(), |button| button.size(FINGER_BUTTON))
        .icon(icon)
        .accessibility_label(label.clone())
        .tooltip(label)
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}

impl Render for Layout {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown();
        if !cx.has_active_drag() {
            self.drop_at = None;
        }
        let keys: Vec<(String, LayoutRow)> =
            shown.iter().map(|s| (row_key_of(s.row), s.row)).collect();
        let key_names: Vec<String> = keys.iter().map(|(key, _)| key.clone()).collect();
        self.rows.retain(&key_names);
        self.glides.order(key_names.iter().cloned());
        let stop = self.rows.stop(&key_names, None, window).map(str::to_owned);
        let manage_categories = self
            .sync
            .store()
            .access(self.community)
            .is_some_and(|access| access.has(Permissions::MANAGE_CATEGORIES));
        let tokens = cx.tokens();
        let drawn: Vec<AnyElement> = shown
            .iter()
            .map(|s| {
                let row = s.row;
                let key = row_key_of(row);
                let focus = self
                    .rows
                    .handle(&key, stop.as_deref() == Some(key.as_str()), cx);
                let movable = self.manages(row);
                let heading = !matches!(row, LayoutRow::Channel { .. });
                let marked = self
                    .drop_at
                    .filter(|(at, _)| *at == row)
                    .map(|(_, side)| side);
                let glyph = s.ty.map(|ty| match glyph_kind(ty) {
                    GlyphKind::Text => Icon::Hash,
                    GlyphKind::Voice => Icon::SpeakerHigh,
                    GlyphKind::Plugin => Icon::PuzzlePiece,
                    GlyphKind::Other => Icon::CircleDashed,
                });
                let drag_label: SharedString = match row {
                    LayoutRow::Category(_) => tr::channel_layout::drag_category(&s.name).into(),
                    _ => tr::drag_channel(&s.name).into(),
                };
                let row_element = h_flex()
                    .id(SharedString::from(key.clone()))
                    .role(Role::ListItem)
                    .aria_label(s.name.clone())
                    .track_focus(&focus)
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .when(heading, |row| row.mt_1().font_weight(FontWeight::SEMIBOLD))
                    .when(!heading, |row| row.pl_7().text_color(tokens.ink_muted))
                    .when(marked == Some(Side::Before), |row| {
                        row.border_t_2().border_color(tokens.accent)
                    })
                    .when(marked == Some(Side::After), |row| {
                        row.border_b_2().border_color(tokens.accent)
                    })
                    .when(marked == Some(Side::On), |row| row.bg(tokens.accent_soft))
                    .focus_visible(|row| row.border_1().border_color(tokens.accent))
                    .map(|line| match movable {
                        true => {
                            let layout = cx.entity().downgrade();
                            let name = SharedString::from(s.name.clone());
                            let carried = key.clone();
                            line.child(drag_handle(
                                SharedString::from(format!("drag-{key}")),
                                drag_label.clone(),
                                None,
                                true,
                                move |window, cx| {
                                    let _ = layout.update(cx, |layout, cx| {
                                        layout.rows.pick_up(&carried, name.clone(), window, cx);
                                    });
                                },
                            ))
                        }
                        // Keeps the names in line with those of rows that move.
                        false => line.child(
                            KitIcon::new(Icon::DotsSixVertical)
                                .small()
                                .text_color(gpui_kit::transparent_black()),
                        ),
                    })
                    .children(glyph.map(|glyph| KitIcon::new(glyph).small()))
                    .child(div().flex_1().min_w_0().truncate().child(s.name.clone()))
                    .when(movable, |line| line.children(self.row_buttons(s)))
                    .when(movable, |line| {
                        line.on_drag(
                            LayoutDrag {
                                row,
                                label: drag_label,
                            },
                            |drag, _, _, cx| {
                                let label = drag.label.clone();
                                cx.new(|_| DragGhost::new(label))
                            },
                        )
                    })
                    .on_drag_move(cx.listener(
                        move |layout, event: &DragMoveEvent<LayoutDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) {
                                return;
                            }
                            let dragged = event.drag(cx).row;
                            let middle = event.bounds.top() + event.bounds.size.height / 2.;
                            let lower = event.event.position.y >= middle;
                            let side = match (heading, lower) {
                                (_, false) => Side::Before,
                                (true, true) => Side::On,
                                (false, true) => Side::After,
                            };
                            // Marked only where dropping would move something, as
                            // `getDropOperation` refuses everywhere else.
                            let at = layout
                                .plan(dragged, row, side)
                                .is_some()
                                .then_some((row, side));
                            if layout.drop_at != at {
                                layout.drop_at = at;
                                cx.notify();
                            }
                        },
                    ))
                    .on_drop(cx.listener(|layout, drag: &LayoutDrag, window, cx| {
                        if let Some((target, side)) = layout.drop_at.take() {
                            layout.drop_row(drag.row, target, side, window, cx);
                        }
                    }));
                self.glides.row(key, row_element).into_any_element()
            })
            .collect();
        let sync = self.sync.clone();
        let community = self.community;
        v_flex()
            .gap_3()
            .child(hint(tr::channel_layout::hint(), cx))
            .children(failed("layout-failed", self.error.clone(), cx))
            .child(
                v_flex()
                    .id("layout-list")
                    .role(Role::List)
                    .aria_label(tr::channel_layout::list_label())
                    // A row picked up takes its keys before the row does, so Enter and Space put
                    // it down without also pressing it.
                    .capture_key_down(cx.listener({
                        let keys = keys.clone();
                        move |layout, event: &KeyDownEvent, window, cx| {
                            if layout.rows.carrying(window) {
                                layout.key_down(&keys, event, window, cx)
                            }
                        }
                    }))
                    .on_key_down(
                        cx.listener(move |layout, event: &KeyDownEvent, window, cx| {
                            layout.key_down(&keys, event, window, cx)
                        }),
                    )
                    .children(drawn),
            )
            .when(manage_categories, |panel| {
                panel.child(
                    h_flex().child(
                        Button::new("layout-new-category")
                            .outline()
                            .icon(Icon::Plus)
                            .label(tr::new_category())
                            .on_click(move |_, window, cx| {
                                let form = cx.new(|cx| {
                                    CreateCategory::new(sync.clone(), community, window, cx)
                                });
                                open(tr::new_category().into(), form, Enter::InFields, window, cx);
                            }),
                    ),
                )
            })
    }
}
