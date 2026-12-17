//! The narrow column of the caller's communities (`CommunityRail.tsx`, `RailFolder.tsx`), in the
//! order they arranged them, gathered into folders as they chose (`aspen_client_core::rail`).
//! Dropping one community on another makes a folder of the two, dropping one on a folder adds
//! it, and a folder left with one community goes. A closed folder is a tile of its first four
//! pictures that speaks for its communities: their unread mark, their tags, and the current
//! one's ring; pressing it opens it in place, its communities standing on its tint below it.
//! Its menu, from a right click or its options button, renames, tints, and ungroups it. The
//! arrangement follows the account (`RAIL_ORDER` and `RAIL_FOLDERS`, written together), and
//! the deployment keeps its share of the order as the order of the caller's memberships. A
//! community's menu, from a right click, is `CommunityMenu`'s ([`Home::community_menu`]).
//!
//! Every deployment the account is signed in to stands on the one rail (`useSources`), another
//! deployment's communities marked with a globe and named with their deployment; choosing one
//! shows that deployment (`abroad`). Each deployment keeps its own communities' order.
//!
//! The rail is one list: the arrow keys move among its rows, Alt with an arrow moves the row
//! focused ([`step_in_rail`]), Enter opens a community or opens and closes a folder, and the
//! Menu key or Shift+F10 opens the menu of the row focused.

use super::dms::{RoundEntry, round_entry};
use super::marks::{framed_badge, unread_dot};
use super::rows::{RowKey, Rows, drag_handle, row_key};
use super::{DragGhost, Home, with_menu};
use crate::avatar::{AvatarSize, avatar};
use crate::copy_id::{self, IdThing};
use crate::dialogs::Enter;
use crate::failure::say_failure;
use crate::icons::{Icon, Weight};
use crate::joining::invites::{offers_invites, open_invites};
use crate::joining::{AddStep, open_add_community};
use crate::manage::menus::{self, LevelOf};
use crate::manage::open_confirm;
use crate::manage::settings::open_settings;
use crate::motion::{self, Appear, Glides};
use crate::named_menu::NamedDropdownMenu as _;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::channel_list::{
    PlaceMarks, RailMarks, folder_label, folder_marks, folder_name, place_label,
    trimmed_folder_name,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::notify_rules::UnreadPlace;
use aspen_client_core::preferences::{
    AccountValue, FolderColor, RAIL_FOLDERS, RAIL_ORDER, RailFolder,
};
use aspen_client_core::rail::{
    FolderChange, RailEntry, RailLayout, RailUnit, arrange, folder_id_of, folder_key, move_in_rail,
    rail_key, sequence, step_in_rail, ungroup_folder, update_folder,
};
use aspen_client_core::reorder::Side;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::{Status, Sync};
use aspen_client_markup::links::community_url;
use aspen_wire::{CommunityId, IconId};
use futures::FutureExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

/// The rail's width, and its rows'.
const RAIL_WIDTH: f32 = 64.;
const ROW_WIDTH: f32 = 56.;
/// A tile's corners: a folder's, and an open folder's band.
const TILE_RADIUS: f32 = 16.;

#[derive(Default)]
pub(super) struct RailState {
    rows: Rows,
    /// The arrangement last saved, with the save's number, shown until the deployment answers.
    moved: Option<(u64, RailLayout)>,
    saves: u64,
    /// Where what is held over the rail would land: by the row of that key, on which side.
    drop_at: Option<(String, Side)>,
    /// The folder whose menu is open from its options button.
    menu_open: Option<String>,
    /// The rows, which glide to new places as the rail's order changes.
    glides: Glides,
    /// The folders the reader opened here since the rail was first drawn, whose communities
    /// drop into place as they appear.
    opened_here: HashSet<String>,
}

/// What a row of the rail is dragged by.
#[derive(Clone)]
pub(super) struct RailDrag {
    key: String,
    label: SharedString,
}

struct Place {
    /// The domain of the deployment it is on; `None` for the home.
    domain: Option<String>,
    id: CommunityId,
    key: String,
}

impl RailEntry for Place {
    fn rail_key(&self) -> String {
        self.key.clone()
    }
}

/// What the rail shows of one community.
#[derive(Clone)]
struct Shown {
    domain: Option<String>,
    /// Its deployment's.
    sync: Sync,
    id: CommunityId,
    key: String,
    name: String,
    icon: Option<IconId>,
    marks: PlaceMarks,
}

enum Row {
    Community {
        shown: Shown,
        /// The open folder it stands in: its tint, and whether it is that folder's last.
        band: Option<(FolderColor, bool)>,
        /// Whether it is in a folder the reader opened here, and drops into place.
        dropping: bool,
    },
    Folder {
        folder: RailFolder,
        members: Vec<Shown>,
        marks: PlaceMarks,
        /// Whether it is closed over the community shown.
        current: bool,
    },
}

impl Row {
    fn key(&self) -> String {
        match self {
            Row::Community { shown, .. } => shown.key.clone(),
            Row::Folder { folder, .. } => folder_key(&folder.id),
        }
    }
}

/// A community's key on the rail, `domain` naming the deployment it is on (`None` for the
/// home).
fn key_of(domain: Option<&str>, community: CommunityId) -> String {
    rail_key(domain, &community.0.to_string())
}

/// The communities `store` holds, of the deployment named `domain`.
fn places_in(store: &RecordStore, domain: Option<&str>) -> Vec<Place> {
    store
        .communities()
        .iter()
        .map(|community| Place {
            domain: domain.map(str::to_owned),
            id: community.id,
            key: key_of(domain, community.id),
        })
        .collect()
}

fn tint(color: FolderColor, cx: &App) -> Rgba {
    let tokens = cx.tokens();
    match color {
        FolderColor::Accent => tokens.folder_accent,
        FolderColor::Sky => tokens.folder_sky,
        FolderColor::Violet => tokens.folder_violet,
        FolderColor::Rose => tokens.folder_rose,
        FolderColor::Amber => tokens.folder_amber,
        FolderColor::Slate => tokens.folder_slate,
    }
}

fn color_name(color: FolderColor) -> String {
    match color {
        FolderColor::Accent => tr::folders::colors::accent(),
        FolderColor::Sky => tr::folders::colors::sky(),
        FolderColor::Violet => tr::folders::colors::violet(),
        FolderColor::Rose => tr::folders::colors::rose(),
        FolderColor::Amber => tr::folders::colors::amber(),
        FolderColor::Slate => tr::folders::colors::slate(),
    }
}

impl Home {
    /// Every deployment the account is signed in to, the home first, with its domain.
    fn sources(&self) -> Vec<(Option<String>, Sync)> {
        let abroad = self
            .deployments
            .list()
            .into_iter()
            .map(|deployment| deployment.domain);
        std::iter::once(None)
            .chain(abroad.map(Some))
            .filter_map(|domain| {
                let sync = self.sync_at(domain.as_deref())?;
                Some((domain, sync))
            })
            .collect()
    }

    /// The rail key of the community shown, while one is.
    fn current_key(&self) -> Option<String> {
        self.community
            .filter(|_| !self.dms && self.personal.is_none())
            .map(|community| key_of(self.shown.as_deref(), community))
    }

    /// Every community on the rail, of every deployment.
    fn places(&self) -> Vec<Place> {
        self.sources()
            .iter()
            .flat_map(|(domain, sync)| places_in(&sync.store(), domain.as_deref()))
            .collect()
    }

    /// The rail's arrangement: the one being saved, else the account's.
    fn rail_layout(&self) -> RailLayout {
        if let Some((_, moved)) = &self.rail.moved {
            return moved.clone();
        }
        let preferences = self.home_sync.preferences();
        RailLayout {
            order: preferences.account(&RAIL_ORDER),
            folders: preferences.account(&RAIL_FOLDERS),
        }
    }

    /// What `change` makes of the rail as it stands.
    fn rail_change(
        &self,
        change: impl FnOnce(&[RailUnit<'_, Place>]) -> Option<RailLayout>,
    ) -> Option<RailLayout> {
        let layout = self.rail_layout();
        let places = self.places();
        change(&arrange(&places, &layout))
    }

    fn rail_rows(&self) -> Vec<Row> {
        let layout = self.rail_layout();
        let sources: Vec<(Option<String>, Sync, RailMarks)> = self
            .sources()
            .into_iter()
            .map(|(domain, sync)| {
                let marks = {
                    let store = sync.store();
                    RailMarks::read(&store, store.do_not_disturb())
                };
                (domain, sync, marks)
            })
            .collect();
        let places = self.places();
        let shown = |place: &Place| {
            let (_, sync, marks) = sources
                .iter()
                .find(|(domain, ..)| *domain == place.domain)
                .expect("each place is of a source");
            let store = sync.store();
            let community = store.community(place.id);
            Shown {
                domain: place.domain.clone(),
                sync: sync.clone(),
                id: place.id,
                key: place.key.clone(),
                name: community.map(|c| c.name.clone()).unwrap_or_default(),
                icon: community.and_then(|c| c.icon),
                marks: marks.of(&store, UnreadPlace::Community(place.id)),
            }
        };
        let current = self.current_key();
        let mut rows = Vec::new();
        for unit in arrange(&places, &layout) {
            match unit {
                RailUnit::Community(place) => rows.push(Row::Community {
                    shown: shown(place),
                    band: None,
                    dropping: false,
                }),
                RailUnit::Folder { folder, entries } => {
                    let members: Vec<Shown> = entries.iter().map(|place| shown(place)).collect();
                    let each: Vec<PlaceMarks> = members.iter().map(|m| m.marks).collect();
                    let current = !folder.open
                        && members
                            .iter()
                            .any(|m| current.as_deref() == Some(m.key.as_str()));
                    let open = folder.open;
                    let color = folder.color;
                    let dropping = self.rail.opened_here.contains(&folder.id);
                    rows.push(Row::Folder {
                        marks: folder_marks(open, &each),
                        folder,
                        members: members.clone(),
                        current,
                    });
                    if open {
                        let last = members.len().saturating_sub(1);
                        rows.extend(members.into_iter().enumerate().map(|(at, shown)| {
                            Row::Community {
                                shown,
                                band: Some((color, at == last)),
                                dropping,
                            }
                        }));
                    }
                }
            }
        }
        rows
    }

    /// Shows `layout` at once and saves it to the account; `reordered` when the communities'
    /// order changed, which the deployment then keeps too.
    fn save_rail(
        &mut self,
        layout: RailLayout,
        reordered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rail.saves += 1;
        let save = self.rail.saves;
        self.rail.moved = Some((save, layout.clone()));
        // Each deployment keeps the order of its own communities.
        let ordered: Vec<(Sync, Vec<CommunityId>)> = if reordered {
            let places = self.places();
            let units = arrange(&places, &layout);
            let sequence = sequence(&units);
            self.sources()
                .into_iter()
                .map(|(domain, sync)| {
                    let ids = sequence
                        .iter()
                        .filter_map(|key| places.iter().find(|place| place.key == *key))
                        .filter(|place| place.domain == domain)
                        .map(|place| place.id)
                        .collect();
                    (sync, ids)
                })
                .collect()
        } else {
            Vec::new()
        };
        let home_sync = self.home_sync.clone();
        cx.spawn_in(window, async move |home, cx| {
            let values = [
                AccountValue::new(&RAIL_ORDER, &layout.order),
                AccountValue::new(&RAIL_FOLDERS, &layout.folders),
            ];
            let mut failures = Vec::new();
            if let Err(error) = home_sync.set_account_preferences(&values).await {
                failures.push((home_sync.clone(), error));
            }
            for (sync, ids) in ordered {
                if let Err(error) = sync.reorder_communities(&ids).await {
                    failures.push((sync, error));
                }
            }
            let _ = home.update_in(cx, |home, window, cx| {
                if let Some((sync, error)) = failures.first() {
                    say_failure(sync, error, window, cx);
                }
                if home.rail.moved.as_ref().is_some_and(|(at, _)| *at == save) {
                    home.rail.moved = None;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rail_dropped(&mut self, dragged: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, side)) = self.rail.drop_at.take() else {
            return;
        };
        let moved = self.rail_change(|units| {
            move_in_rail(units, dragged, &key, side, || {
                uuid::Uuid::now_v7().to_string()
            })
        });
        if let Some(layout) = moved {
            self.save_rail(layout, true, window, cx);
        }
    }

    fn toggle_folder(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let layout = self.rail_layout();
        let Some(open) = layout.folders.iter().find(|f| f.id == id).map(|f| f.open) else {
            return;
        };
        let change = FolderChange {
            open: Some(!open),
            ..FolderChange::default()
        };
        if let Some(layout) = self.rail_change(|units| Some(update_folder(units, id, &change))) {
            if open {
                self.rail.opened_here.remove(id);
            } else {
                self.rail.opened_here.insert(id.to_owned());
            }
            self.save_rail(layout, false, window, cx);
        }
    }

    fn change_folder(
        &mut self,
        id: &str,
        change: FolderChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(layout) = self.rail_change(|units| Some(update_folder(units, id, &change))) {
            self.save_rail(layout, false, window, cx);
        }
    }

    fn ungroup(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(layout) = self.rail_change(|units| Some(ungroup_folder(units, id))) {
            self.save_rail(layout, true, window, cx);
        }
    }

    fn rail_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(focused) = self.rail.rows.focused(window) else {
            return;
        };
        let keys: Vec<String> = self.rail_rows().iter().map(Row::key).collect();
        let Some(at) = keys.iter().position(|key| *key == focused) else {
            return;
        };
        let carrying = self.rail.rows.carrying(window);
        match row_key(&event.keystroke, at, keys.len(), carrying) {
            Some(RowKey::Focus(to)) => self.rail.rows.focus(&keys[to], window, cx),
            Some(RowKey::Move(step)) => {
                if let Some(layout) = self.rail_change(|units| step_in_rail(units, &focused, step))
                {
                    self.save_rail(layout, true, window, cx);
                    self.rail.rows.moved(step, cx);
                }
            }
            Some(RowKey::PutDown) => self.rail.rows.put_down(cx),
            None => return,
        }
        cx.stop_propagation();
    }

    /// Asks for a folder's new name.
    fn rename_folder(&mut self, folder: RailFolder, window: &mut Window, cx: &mut Context<Self>) {
        let home = cx.entity().downgrade();
        let rename = cx.new(|cx| RenameFolder::new(home, folder, window, cx));
        // Enter in the name saves it, and closes the dialog where there was a change to save.
        let enter = Enter::submits(&rename, |rename, window, cx| {
            if rename.save(window, cx) {
                window.close_dialog(cx);
            }
        });
        let form = rename.clone();
        crate::unsaved::open(&form, enter, window, cx, move |dialog, _, _| {
            dialog
                .title(tr::folders::rename_heading())
                .child(rename.clone())
        });
    }

    /// A folder's menu: rename it, tint it, or ungroup it.
    fn folder_menu(
        &self,
        folder: &RailFolder,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let home = cx.entity().downgrade();
        let folder = folder.clone();
        move |popup, window, cx| {
            let (rename, ungroup) = (home.clone(), home.clone());
            let (renamed, ungrouped) = (folder.clone(), folder.id.clone());
            let tints = home.clone();
            let (id, chosen) = (folder.id.clone(), folder.color);
            popup
                .accessibility_label(tr::folders::options(folder_name(&folder)))
                .item(
                    PopupMenuItem::new(tr::folders::rename()).on_click(move |_, window, cx| {
                        let folder = renamed.clone();
                        let _ =
                            rename.update(cx, |home, cx| home.rename_folder(folder, window, cx));
                    }),
                )
                .submenu(tr::folders::color(), window, cx, move |menu, _, _| {
                    FolderColor::ALL.into_iter().fold(menu, |menu, color| {
                        let (home, id) = (tints.clone(), id.clone());
                        menu.item(
                            PopupMenuItem::new(color_name(color))
                                .checked(color == chosen)
                                .on_click(move |_, window, cx| {
                                    let change = FolderChange {
                                        color: Some(color),
                                        ..FolderChange::default()
                                    };
                                    let _ = home.update(cx, |home, cx| {
                                        home.change_folder(&id, change, window, cx)
                                    });
                                }),
                        )
                    })
                })
                .item(
                    PopupMenuItem::new(tr::folders::ungroup()).on_click(move |_, window, cx| {
                        let _ = ungroup.update(cx, |home, cx| home.ungroup(&ungrouped, window, cx));
                    }),
                )
        }
    }

    /// A community's menu (`CommunityMenu`): mark every channel of it read, while one is unread;
    /// what its channels without a setting of their own tell of, as its settings choose; invite
    /// people, for holders of Create invites or Manage invites; its settings; copy the link to
    /// it; and leave it, for anyone but its owner, once they confirm. Leaving the community shown
    /// goes home as any way of losing it does, the shown community being settled on the first
    /// the caller is still in (`Home::settle`). The ID wizard's Copy community ID comes last,
    /// while the wizard is on.
    fn community_menu(
        &self,
        shown: &Shown,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let (sync, io) = (shown.sync.clone(), self.io.clone());
        let (community, name, unread) = (shown.id, shown.name.clone(), shown.marks.unread);
        move |popup, window, cx| {
            let (channels, leaves) = {
                let store = sync.store();
                let channels: Vec<_> = store
                    .channels(community)
                    .iter()
                    .map(|channel| channel.id)
                    .collect();
                let owner = store.community(community).and_then(|held| held.owner);
                let leaves = store.my_user_id().is_some_and(|me| owner != Some(me));
                (channels, leaves)
            };
            let link = community_url(sync.client().base_url(), &community.0.to_string());
            let (reading, inviting, setting, leaving) =
                (sync.clone(), sync.clone(), sync.clone(), sync.clone());
            let io = io.clone();
            let left = name.clone();
            popup
                .accessibility_label(tr::mute::options(&name))
                .when(unread, |popup| {
                    popup.item(
                        PopupMenuItem::new(tr::context_menu::mark_read())
                            .icon(Icon::CheckCircle)
                            .on_click(move |_, window, cx| {
                                let (sync, channels) = (reading.clone(), channels.clone());
                                window
                                    .spawn(cx, async move |cx| {
                                        if let Err(error) = sync.mark_channels_read(&channels).await
                                        {
                                            let _ = cx.update(|window, cx| {
                                                say_failure(&sync, &error, window, cx)
                                            });
                                        }
                                    })
                                    .detach();
                            }),
                    )
                })
                .map(|popup| {
                    menus::notifications(popup, &sync, LevelOf::Community(community), window, cx)
                })
                .when(offers_invites(&sync, community), |popup| {
                    popup.item(
                        PopupMenuItem::new(tr::invite_people())
                            .icon(Icon::UserPlus)
                            .on_click(move |_, window, cx| {
                                open_invites(&inviting, community, window, cx)
                            }),
                    )
                })
                .item(
                    PopupMenuItem::new(tr::community_settings::open())
                        .icon(Icon::Gear)
                        .on_click(move |_, window, cx| {
                            open_settings(&setting, &io, community, window, cx)
                        }),
                )
                .when_some(link, |popup, link| {
                    popup.item(
                        PopupMenuItem::new(tr::reports::copy_link())
                            .icon(Icon::Link)
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                                window.push_notification(
                                    Notification::new().message(tr::self_links::copied_link()),
                                    cx,
                                );
                            }),
                    )
                })
                .when(leaves, |popup| {
                    popup.separator().item(
                        PopupMenuItem::new(tr::community_settings::leave())
                            .icon(Icon::SignOut)
                            .danger()
                            .on_click(move |_, window, cx| {
                                open_confirm(
                                    &leaving,
                                    tr::context_menu::leave_heading(&left).into(),
                                    tr::community_settings::leave_confirm(&left).into(),
                                    tr::community_settings::leave().into(),
                                    None,
                                    Rc::new(move |sync: Sync, ()| {
                                        async move { sync.leave_community(community).await }
                                            .boxed_local()
                                    }),
                                    window,
                                    cx,
                                )
                            }),
                    )
                })
                .map(|popup| copy_id::menu_item(popup, &sync, community.0, IdThing::Community))
        }
    }

    pub(super) fn rail(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let rows = self.rail_rows();
        let keys: Vec<String> = rows.iter().map(Row::key).collect();
        self.rail.rows.retain(&keys);
        self.rail.glides.order(keys.iter().cloned());
        if !cx.has_active_drag() {
            self.rail.drop_at = None;
        }
        let current = self.current_key();
        let stop = self
            .rail
            .rows
            .stop(&keys, current.as_deref(), window)
            .map(str::to_owned);
        let count = rows.len();
        let loading = count == 0 && self.home_sync.status() == Status::Bootstrapping;
        let drawn: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(at, row)| {
                let key = row.key();
                let focus = self
                    .rail
                    .rows
                    .handle(&key, stop.as_deref() == Some(key.as_str()), cx);
                let dropping = matches!(row, Row::Community { dropping: true, .. });
                let row = self.rail_row(row, at, count, &focus, current.as_deref(), window, cx);
                let row = if dropping {
                    motion::appear(
                        SharedString::from(format!("rail-drop-{key}")),
                        Appear::Drop,
                        row,
                        cx,
                    )
                    .into_any_element()
                } else {
                    row
                };
                self.rail.glides.row(key, row).into_any_element()
            })
            .collect();
        v_flex()
            .id("rail")
            .role(Role::Navigation)
            .aria_label(tr::communities_label())
            .w(px(RAIL_WIDTH))
            .h_full()
            .flex_none()
            .items_center()
            .py_3()
            .overflow_y_scroll()
            .bg(tokens.surface_rail)
            .border_e(px(1.), cx)
            .border_color(tokens.line)
            .child(self.personal_entry(window, cx))
            .child(self.dms_entry(window, cx))
            .child(
                div()
                    .flex_none()
                    .w(px(32.))
                    .h(px(2.))
                    .my_1()
                    .rounded_full()
                    .bg(tokens.line),
            )
            .when(loading, |rail| {
                rail.gap_2().child(
                    waiting::loading("rail-loading")
                        .items_center()
                        .gap_2()
                        .children(
                            (0..3).map(|_| {
                                waiting::skeleton().size(px(48.)).flex_none().rounded_full()
                            }),
                        ),
                )
            })
            .child(
                v_flex()
                    .id("rail-list")
                    .role(Role::ListBox)
                    .aria_label(tr::communities_label())
                    .items_center()
                    // A row picked up takes its keys before the row does, so Enter and Space put
                    // it down without also pressing it.
                    .capture_key_down(cx.listener(|home, event: &KeyDownEvent, window, cx| {
                        if home.rail.rows.carrying(window) {
                            home.rail_key_down(event, window, cx)
                        }
                    }))
                    .on_key_down(cx.listener(Self::rail_key_down))
                    .children(drawn),
            )
            .child(self.add_community_button(cx))
            .when(crate::admin::offered(&self.home_sync), |rail| {
                rail.child(
                    div()
                        .flex_none()
                        .w(px(32.))
                        .h(px(1.))
                        .my_2()
                        .bg(tokens.line),
                )
                .child(self.admin_entry(window, cx))
            })
            .children(self.account_switcher(cx))
            .into_any_element()
    }

    /// The way to the dashboard (`AdminLink`), with how many report cases await review for a
    /// reviewer.
    fn admin_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.home_sync.ensure_open_reports();
        let reports = self.home_sync.store().open_reports().unwrap_or(0);
        let label = if reports == 0 {
            tr::admin::open()
        } else {
            tr::admin::open_with_reports(reports)
        };
        round_entry(
            RoundEntry {
                id: "rail-admin",
                tooltip: label.clone(),
                label,
                icon: Icon::Gauge,
                current: self.admin.is_some(),
                unread: false,
                badge: reports,
                focus: self.admin_focus.clone(),
            },
            cx.listener(|home, _: &(), window, cx| home.open_admin(None, window, cx)),
            window,
            cx,
        )
    }

    /// The rail's way to make or join a community, after the communities.
    fn add_community_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let label: SharedString = tr::add_community().into();
        let tooltip = label.clone();
        div()
            .id("rail-add-community")
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .mt_1()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(48.))
            .rounded_full()
            .border_1()
            .border_dashed()
            .border_color(tokens.line)
            .text_color(tokens.ink_muted)
            .cursor_pointer()
            .hover(|tile| tile.border_color(tokens.accent).text_color(tokens.accent))
            .focusable()
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_click(
                cx.listener(|home, _: &ClickEvent, window, cx| home.add_community(window, cx)),
            )
            .on_key_down(cx.listener(|home, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    home.add_community(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(KitIcon::new(Icon::Plus).size(px(22.)))
    }

    /// Opens the add dialog of the home, which a community made or joined there opens in.
    fn add_community(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_deployment(None, window, cx);
        let servers = self.servers(cx);
        open_add_community(
            &self.home_sync,
            &self.navigate,
            servers,
            AddStep::Choose,
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn rail_row(
        &mut self,
        row: Row,
        at: usize,
        count: usize,
        focus: &FocusHandle,
        current: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let key = row.key();
        let ring_focus = focus.is_focused(window) && window.last_input_was_keyboard();
        let drop_at = self
            .rail
            .drop_at
            .as_ref()
            .filter(|(over, _)| *over == key)
            .map(|(_, side)| *side);
        let (label, drag_label, selected, expanded) = match &row {
            Row::Community { shown, .. } => (
                place_label(&rail_name(shown), shown.marks),
                tr::drag_community(rail_name(shown)),
                current == Some(shown.key.as_str()),
                None,
            ),
            Row::Folder {
                folder,
                members,
                marks,
                current,
            } => (
                folder_label(folder, members.len(), *marks),
                tr::folders::drag(folder_name(folder)),
                *current,
                Some(folder.open),
            ),
        };
        let tile = match &row {
            Row::Community { shown, .. } => {
                self.community_tile(shown, selected, ring_focus, drop_at == Some(Side::On), cx)
            }
            Row::Folder {
                folder,
                members,
                marks,
                current,
            } => self.folder_tile(
                folder,
                members,
                *marks,
                *current,
                ring_focus,
                drop_at == Some(Side::On),
                cx,
            ),
        };
        let line = drop_at.filter(|side| *side != Side::On).map(|side| {
            div()
                .absolute()
                .left(px((ROW_WIDTH - 48.) / 2.))
                .w(px(48.))
                .h(px(2.))
                .rounded_full()
                .bg(tokens.accent)
                .map(|line| match side {
                    Side::Before => line.top(px(-1.)),
                    Side::After | Side::On => line.bottom(px(-1.)),
                })
        });
        let (click_key, over_key) = (key.clone(), key.clone());
        let name: SharedString = match &row {
            Row::Community { shown, .. } => rail_name(shown),
            Row::Folder { folder, .. } => folder_name(folder),
        }
        .into();
        // Shown only while the handle holds the keyboard's focus in the web client, which a handle
        // that is no Tab stop never does: it is there for screen readers.
        let handle = div()
            .absolute()
            .bottom_0()
            .right(px((ROW_WIDTH - 48.) / 2. - 6.))
            .child(drag_handle(
                ElementId::Name(format!("drag-{key}").into()),
                drag_label.clone().into(),
                None,
                false,
                {
                    let (home, carried) = (cx.entity().downgrade(), key.clone());
                    move |window, cx| {
                        let _ = home.update(cx, |home, cx| {
                            home.rail.rows.pick_up(&carried, name.clone(), window, cx);
                        });
                    }
                },
            ));
        let drag = RailDrag {
            key: key.clone(),
            label: drag_label.into(),
        };
        let row_element = div()
            .id(ElementId::Name(format!("rail-{key}").into()))
            .relative()
            .flex()
            .justify_center()
            .w(px(ROW_WIDTH))
            .cursor_pointer()
            .map(|element| match &row {
                Row::Community { band: None, .. } => element.py_1(),
                Row::Community {
                    band: Some((color, last)),
                    ..
                } => element
                    .pt_1()
                    .bg(tint(*color, cx))
                    .when(*last, |band| {
                        band.pb_2()
                            .rounded_bl(px(TILE_RADIUS))
                            .rounded_br(px(TILE_RADIUS))
                    })
                    .when(!*last, |band| band.pb_1()),
                Row::Folder { folder, .. } => element.pt_1().pb_1().when(folder.open, |band| {
                    band.bg(tint(folder.color, cx))
                        .rounded_tl(px(TILE_RADIUS))
                        .rounded_tr(px(TILE_RADIUS))
                }),
            })
            .test_support()
            .group(SharedString::from(format!("rail-{key}")))
            .track_focus(focus)
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(selected)
            .when_some(expanded, |row, open| row.aria_expanded(open))
            .aria_position_in_set(at + 1)
            .aria_size_of_set(count)
            .on_click(cx.listener(move |home, _: &ClickEvent, window, cx| {
                match folder_id_of(&click_key) {
                    Some(id) => {
                        let id = id.to_owned();
                        home.toggle_folder(&id, window, cx);
                    }
                    None => {
                        let place = home
                            .places()
                            .into_iter()
                            .find(|place| place.key == click_key);
                        if let Some(place) = place {
                            home.choose_place(place.domain.as_deref(), place.id, window, cx);
                        }
                    }
                }
            }))
            .on_drag(drag, |drag, _, _, cx| {
                let label = drag.label.clone();
                cx.new(|_| DragGhost::new(label))
            })
            .on_drag_move(
                cx.listener(move |home, event: &DragMoveEvent<RailDrag>, _, cx| {
                    if !event.bounds.contains(&event.event.position) {
                        return;
                    }
                    let dragged = event.drag(cx).key.clone();
                    let height = f32::from(event.bounds.size.height).max(1.);
                    let down = f32::from(event.event.position.y - event.bounds.top()) / height;
                    let side = if dragged == over_key {
                        None
                    } else if folder_id_of(&dragged).is_some() {
                        Some(if down < 0.5 {
                            Side::Before
                        } else {
                            Side::After
                        })
                    } else if down < 0.25 {
                        Some(Side::Before)
                    } else if down > 0.75 {
                        Some(Side::After)
                    } else {
                        Some(Side::On)
                    };
                    let at = side.map(|side| (over_key.clone(), side));
                    if home.rail.drop_at != at {
                        home.rail.drop_at = at;
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(move |home, drag: &RailDrag, window, cx| {
                home.rail_dropped(&drag.key, window, cx);
            }))
            .child(tile)
            .child(handle)
            .children(line);
        match &row {
            Row::Folder { folder, .. } => with_menu(
                format!("rail-{key}"),
                tr::folders::options(folder_name(folder)),
                row_element,
                self.folder_menu(folder, cx),
            ),
            Row::Community { shown, .. } => with_menu(
                format!("rail-{key}"),
                tr::mute::options(rail_name(shown)),
                row_element,
                self.community_menu(shown),
            ),
        }
    }

    fn community_tile(
        &self,
        shown: &Shown,
        current: bool,
        focused: bool,
        drop_on: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let tokens = cx.tokens();
        div()
            .relative()
            .flex_none()
            .when(shown.marks.unread, |tile| tile.child(unread_dot(cx)))
            .child(avatar(
                &shown.name,
                shown.icon,
                AvatarSize::Lg,
                &shown.sync,
                cx,
            ))
            .children(ring(current, focused, drop_on, true, tokens.accent))
            .when(shown.domain.is_some(), |tile| tile.child(foreign_mark(cx)))
            .child(corner_badge(
                SharedString::from(format!("tags-{}", shown.key)),
                shown.marks.tags,
                cx,
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn folder_tile(
        &mut self,
        folder: &RailFolder,
        members: &[Shown],
        marks: PlaceMarks,
        current: bool,
        focused: bool,
        drop_on: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let tokens = cx.tokens();
        let face = if folder.open {
            div()
                .size(px(48.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(TILE_RADIUS))
                .bg(tint(folder.color, cx))
                .child(
                    KitIcon::new(Icon::FolderOpen)
                        .size(px(22.))
                        .text_color(tokens.ink_muted),
                )
        } else {
            let pictures: Vec<AnyElement> = members
                .iter()
                .take(4)
                .map(|member| avatar(&member.name, member.icon, AvatarSize::Xs, &member.sync, cx))
                .collect();
            let mut pictures = pictures.into_iter();
            let pair = |pictures: &mut std::vec::IntoIter<AnyElement>| {
                div()
                    .flex()
                    .flex_row_dir(cx)
                    .gap(px(2.))
                    .children(pictures.by_ref().take(2))
            };
            div()
                .size(px(48.))
                .p(px(3.))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(2.))
                .rounded(px(TILE_RADIUS))
                .bg(tint(folder.color, cx))
                .child(pair(&mut pictures))
                .child(pair(&mut pictures))
        };
        let name = folder_name(folder);
        let options = tr::folders::options(&name);
        let menu_key = folder.id.clone();
        let shown = focused || self.rail.menu_open.as_deref() == Some(folder.id.as_str());
        let home = cx.entity().downgrade();
        let button = Button::new(ElementId::Name(
            format!("folder-options-{}", folder.id).into(),
        ))
        .ghost()
        .xsmall()
        .icon(Icon::DotsThree)
        .accessibility_label(options.clone())
        .tooltip(options.clone())
        .rounded_full()
        .border_1()
        .border_color(tokens.line)
        .bg(tokens.surface_raised)
        .when(!shown, |button| button.opacity(0.))
        .group_hover(format!("rail-{}", folder_key(&folder.id)), |style| {
            style.opacity(1.)
        })
        .named_menu(options, self.folder_menu(folder, cx))
        .on_open_change(move |open, _, cx| {
            let (open, key) = (*open, menu_key.clone());
            let _ = home.update(cx, |home, cx| {
                home.rail.menu_open = open.then_some(key);
                cx.notify();
            });
        });
        div()
            .relative()
            .flex_none()
            .when(marks.unread, |tile| tile.child(unread_dot(cx)))
            .child(face)
            .children(ring(current, focused, drop_on, false, tokens.accent))
            .child(corner_badge(
                SharedString::from(format!("tags-{}", folder.id)),
                marks.tags,
                cx,
            ))
            .child(
                div()
                    .absolute()
                    .top(px(-4.))
                    .inset_e(px(-4.), cx)
                    .child(button),
            )
    }
}

/// What the rail calls a community: its name, and another deployment's with that deployment's.
fn rail_name(shown: &Shown) -> String {
    match &shown.domain {
        None => shown.name.clone(),
        Some(domain) => tr::deployments::community_at(&shown.name, domain),
    }
}

/// The mark on another deployment's community (`ForeignMark`): a globe over its top end corner,
/// hidden from assistive technology, which hears the deployment in the community's name.
fn foreign_mark(cx: &App) -> Div {
    let tokens = cx.tokens();
    div()
        .absolute()
        .top(px(-4.))
        .inset_e(px(-4.), cx)
        .p(px(2.))
        .rounded_full()
        .border_2()
        .border_color(tokens.surface_rail)
        .bg(tokens.surface_raised)
        .text_color(tokens.ink_muted)
        .child(KitIcon::new(Icon::GlobeSimple.weight(Weight::Bold)).size(px(12.)))
}

/// The ring around a tile: the accent's, out from it, around the community shown, a drop
/// target, and the row focused from the keyboard (fainter).
pub(super) fn ring(
    current: bool,
    focused: bool,
    drop_on: bool,
    round: bool,
    accent: Rgba,
) -> Option<Div> {
    if !(current || focused || drop_on) {
        return None;
    }
    let color = if current || drop_on {
        Hsla::from(accent)
    } else {
        Hsla::from(accent).opacity(0.6)
    };
    Some(
        div()
            .absolute()
            .top(px(-4.))
            .left(px(-4.))
            .size(px(56.))
            .border_2()
            .border_color(color)
            .map(|ring| {
                if round {
                    ring.rounded_full()
                } else {
                    ring.rounded(px(TILE_RADIUS + 4.))
                }
            }),
    )
}

/// The count of a tile's unread tags over its bottom end corner, ringed in the rail's colour
/// (`mention_badge`, named `id` among the tile's children).
pub(super) fn corner_badge(id: impl Into<ElementId>, count: i64, cx: &App) -> AnyElement {
    let ring = cx.tokens().surface_rail;
    framed_badge(
        id,
        count,
        |badge| {
            div()
                .absolute()
                .bottom(px(-4.))
                .inset_e(px(-4.), cx)
                .rounded_full()
                .border_2()
                .border_color(ring)
                .child(badge)
        },
        cx,
    )
}

/// Names a folder; an empty name leaves it called by the plain word.
struct RenameFolder {
    home: WeakEntity<Home>,
    folder: RailFolder,
    input: Entity<InputState>,
    _events: Subscription,
}

impl crate::unsaved::Unsaved for RenameFolder {
    fn unsaved(&self, cx: &App) -> bool {
        self.name(cx) != self.folder.name
    }
}

impl RenameFolder {
    fn new(
        home: WeakEntity<Home>,
        folder: RailFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr::folders::untitled()));
        input.update(cx, |input, cx| {
            input.set_value(folder.name.clone(), window, cx);
            input.focus(window, cx);
        });
        let events = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        RenameFolder {
            home,
            folder,
            input,
            _events: events,
        }
    }

    fn name(&self, cx: &App) -> String {
        trimmed_folder_name(&self.input.read(cx).value()).to_owned()
    }

    /// Saves the name typed, answering whether there was a change to save, which is whether
    /// the dialog closes.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let name = self.name(cx);
        if name == self.folder.name {
            return false;
        }
        let change = FolderChange {
            name: Some(name),
            ..FolderChange::default()
        };
        let id = self.folder.id.clone();
        let _ = self
            .home
            .update(cx, |home, cx| home.change_folder(&id, change, window, cx));
        true
    }
}

impl Render for RenameFolder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unchanged = self.name(cx) == self.folder.name;
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::folders::name_label()),
                    )
                    .child(Input::new(&self.input).aria_label(tr::folders::name_label())),
            )
            .child(
                div().child(
                    Button::new("rename-folder-save")
                        .primary()
                        .label(tr::folders::save())
                        .disabled(unchanged)
                        .on_click(cx.listener(|rename, _, window, cx| {
                            if rename.save(window, cx) {
                                window.close_dialog(cx);
                            }
                        })),
                ),
            )
    }
}
