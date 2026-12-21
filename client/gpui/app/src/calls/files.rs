//! The files of the call the user is in (`FilesPanel.tsx`, `FileDialogs.tsx`), on the call's
//! screen under its tiles: offering one, what others offer the user (not those they silenced,
//! blocked here or on another deployment), their own offers with the time each has left, their
//! transfers with progress, a way to cancel each and to dismiss each once ended, and a file
//! command that failed before any transfer came of it, until dismissed. The engine moves the
//! files (`voice_client::transfers`): an offered file is read from where it lies, a chunk at a
//! time, and a received one written where the user chose before it starts, so every received
//! file is saved as it arrives, but in a browser with no dialog to choose a place in (Firefox,
//! Safari), which holds it for its row's Save button.
//!
//! Every name someone else chose is shown without its format and control characters
//! (`plain_file_name`), so a right-to-left override cannot disguise its extension, and saved
//! under that name with no directories either (`safe_file_name`).

use super::live::Calls;
use crate::dialogs::{self, Enter};
use crate::icons::Icon;
use crate::manage::{failed, hint, labelled};
use crate::named_menu::NamedDropdownMenu as _;
use crate::spoken::said;
use crate::theme::ActiveTokens as _;
use aspen_client_core::call_files::{
    DEFAULT_VALIDITY, Receive, VALIDITY_CHOICES, has_files, receive_modes, safe_file_name,
    time_left, validity_name,
};
use aspen_client_core::i18n::{self, figures, tr};
use aspen_client_core::identity::handle_of;
use aspen_client_core::media::plain_file_name;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_wire::UserId;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{
    Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;
use voice_client::state::{
    EndedBy, FileCommand, FileFailure, FileOfferState, FilesState, TransferRoute, TransferState,
    TransferStatus,
};
use voice_protocol::signal::{TransferMode, TransferRole};
use web_time::{SystemTime, UNIX_EPOCH};

#[cfg(target_family = "wasm")]
mod browser;
#[cfg(not(target_family = "wasm"))]
mod paths;
#[cfg(target_family = "wasm")]
pub use browser::HeldFile;
#[cfg(target_family = "wasm")]
use browser::{can_place, pick, place};
#[cfg(not(target_family = "wasm"))]
pub use paths::{CallFilePicker, HeldFile};
#[cfg(not(target_family = "wasm"))]
use paths::{can_place, pick, place};

/// This device's clock, in milliseconds since the Unix epoch: the one the engine stamps an
/// offer's expiry on as its frame arrives, so the two are compared on one clock.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// What others in the call offer the user and they may still take (`useIncomingOffers`): not
/// those of someone silenced, run out, or already being received or received. One that failed or
/// was cancelled may be accepted again while it stands.
pub fn incoming<'a>(
    files: &'a FilesState,
    store: &RecordStore,
    now_ms: u64,
) -> Vec<&'a FileOfferState> {
    let underway = |offer: Uuid| {
        files.transfers.iter().any(|transfer| {
            transfer.offer == offer
                && transfer.role == TransferRole::Receiver
                && match transfer.status {
                    TransferStatus::Connecting
                    | TransferStatus::Moving
                    | TransferStatus::Completed => true,
                    TransferStatus::Cancelled
                    | TransferStatus::Failed
                    | TransferStatus::Left
                    | TransferStatus::NotPermitted => false,
                }
        })
    };
    files
        .offers
        .iter()
        .filter(|offer| {
            !offer.own
                && !store.silenced(UserId(offer.from))
                && offer.expires_at_ms > now_ms
                && !underway(offer.id)
        })
        .collect()
}

/// How a person is named in the files: their handle, as the TypeScript client's rows name them.
fn handle(store: &RecordStore, user: Uuid) -> String {
    store
        .user(UserId(user))
        .map_or_else(tr::unknown_user, handle_of)
}

/// The time left until `expires_at_ms` on this device's clock.
fn left(expires_at_ms: u64, now_ms: u64) -> String {
    let ms = i64::try_from(expires_at_ms).unwrap_or(i64::MAX)
        - i64::try_from(now_ms).unwrap_or(i64::MAX);
    tr::files::time_left(time_left(ms))
}

/// The relay's limit as the dialogs name it, or nothing on a server that does not relay.
fn limit(relay_mbps: Option<u32>) -> String {
    relay_mbps.map_or_else(String::new, |mbps| tr::files::mbps(i18n::number(mbps)))
}

/// The call's files, while the user is in the call and there are any to show or they may offer
/// one, or a file command failed: under its own heading on the call's screen, or, `titled`
/// false, in the dialog that titles it ([`button`]).
pub fn panel(sync: &Sync, calls: &Entity<Calls>, titled: bool, cx: &App) -> Option<AnyElement> {
    let tokens = cx.tokens();
    let held = calls.read(cx);
    let files = held.files();
    let can_transfer = held.can_transfer();
    let now = now_ms();
    let store = sync.store();
    let incoming = incoming(files, &store, now);
    if !has_files(can_transfer, incoming.len(), files.transfers.len()) && files.failure.is_none() {
        return None;
    }
    let own: Vec<&FileOfferState> = files
        .offers
        .iter()
        .filter(|offer| offer.own && offer.expires_at_ms > now)
        .collect();
    let empty = incoming.is_empty() && own.is_empty() && files.transfers.is_empty();
    let relay_mbps = files.relay_mbps;
    let offer_button = can_transfer.then(|| {
        let calls = calls.clone();
        Button::new("files-offer")
            .outline()
            .icon(Icon::FileArrowUp)
            .label(tr::files::offer())
            .on_click(move |_, window, cx| open_offer(&calls, relay_mbps, window, cx))
    });
    let incoming_rows: Vec<AnyElement> = incoming
        .iter()
        .map(|offer| incoming_row(sync, calls, offer, &store, now, relay_mbps, cx))
        .collect();
    let own_rows: Vec<AnyElement> = own
        .iter()
        .map(|offer| own_row(calls, offer, now, cx))
        .collect();
    let transfer_rows: Vec<AnyElement> = files
        .transfers
        .iter()
        .map(|transfer| transfer_row(calls, transfer, &store, cx))
        .collect();
    Some(
        v_flex()
            .id("call-files")
            .test_support()
            .role(Role::Region)
            .aria_label(tr::files::heading())
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .when(titled, |row| {
                        row.child(
                            div()
                                .id("call-files-heading")
                                .role(Role::Heading)
                                .aria_level(2)
                                .aria_label(tr::files::heading())
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.ink_muted)
                                .child(tr::files::heading()),
                        )
                    })
                    .children(offer_button),
            )
            .children(
                files
                    .failure
                    .as_ref()
                    .map(|failure| failure_row(calls, failure, cx)),
            )
            .when(empty, |panel| {
                panel.child(
                    said("files-nothing", tr::files::nothing())
                        .test_support()
                        .text_sm()
                        .text_color(tokens.ink_muted),
                )
            })
            .children(list(
                "files-incoming",
                tr::files::offered_to_you(),
                incoming_rows,
                cx,
            ))
            .children(list("files-own", tr::files::your_offers(), own_rows, cx))
            .children(list(
                "files-transfers",
                tr::files::transfers(),
                transfer_rows,
                cx,
            ))
            .into_any_element(),
    )
}

/// Whether the call's files are the call bar's rather than its screen's: on a phone or tablet
/// (`FilesButton`), and where the call is pages (`calls::pages`), which have no room for them.
/// The TypeScript client offers them on neither in a narrow window on a computer.
pub fn on_the_bar(window: &Window) -> bool {
    crate::layout::touch_only() || !crate::layout::medium_window(window)
}

/// The call bar's way to the call's files where the call's screen does not show them
/// ([`on_the_bar`]): a button opening them in a dialog, counting the offers waiting for the user,
/// so one is not missed while the files are out of sight; nothing while there are none to show and
/// the user may offer none.
pub fn button(sync: &Sync, calls: &Entity<Calls>, cx: &App) -> Option<AnyElement> {
    let held = calls.read(cx);
    let files = held.files();
    let waiting = incoming(files, &sync.store(), now_ms()).len();
    if !has_files(held.can_transfer(), waiting, files.transfers.len()) {
        return None;
    }
    let label = if waiting == 0 {
        tr::files::heading()
    } else {
        tr::files::heading_with_offers(waiting as u64)
    };
    let count = i64::try_from(waiting).unwrap_or(i64::MAX);
    let (sync, calls) = (sync.clone(), calls.clone());
    Some(
        div()
            .relative()
            .w_full()
            .child(
                Button::new("call-files")
                    .ghost()
                    .w_full()
                    .icon(Icon::FolderOpen)
                    .accessibility_label(label.clone())
                    .tooltip(label)
                    .on_click(move |_, window, cx| {
                        let (sync, calls) = (sync.clone(), calls.clone());
                        dialogs::open(window, cx, Enter::Nothing, move |dialog, _, cx| {
                            dialog
                                .title(tr::files::heading())
                                .w(px(480.))
                                .children(panel(&sync, &calls, false, cx))
                        });
                    }),
            )
            .child(crate::home::marks::framed_badge(
                "call-files-offers",
                count,
                |badge| {
                    div()
                        .absolute()
                        .top(px(2.))
                        .inset_s(relative(0.5), cx)
                        .ms(px(8.), cx)
                        .child(badge)
                },
                cx,
            ))
            .into_any_element(),
    )
}

/// A list of rows under its small heading, which also names it; nothing when it has no rows.
fn list(id: &'static str, label: String, rows: Vec<AnyElement>, cx: &App) -> Option<AnyElement> {
    if rows.is_empty() {
        return None;
    }
    let tokens = cx.tokens();
    Some(
        v_flex()
            .gap_1()
            .child(
                div()
                    .id(SharedString::from(format!("{id}-heading")))
                    .role(Role::Heading)
                    .aria_level(3)
                    .aria_label(label.clone())
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.ink_faint)
                    .child(label.to_uppercase()),
            )
            .child(
                v_flex()
                    .id(id)
                    .test_support()
                    .role(Role::List)
                    .aria_label(label)
                    .gap_1()
                    .children(rows),
            )
            .into_any_element(),
    )
}

/// A row of the panel: a glyph, what it is, and its buttons at the end.
fn row(id: String, glyph: Icon, cx: &App) -> Stateful<Div> {
    let tokens = cx.tokens();
    h_flex()
        .id(ElementId::Name(id.into()))
        .role(Role::ListItem)
        .items_center()
        .gap_3()
        .rounded_md()
        .bg(tokens.surface_raised)
        .px_3()
        .py_2()
        .text_sm()
        .child(
            KitIcon::new(glyph)
                .size(px(16.))
                .flex_none()
                .text_color(tokens.ink_muted),
        )
}

/// A row's small button.
fn small(id: String, label: String) -> Button {
    Button::new(ElementId::Name(id.into()))
        .outline()
        .xsmall()
        .label(label)
}

/// A file's name over a muted line about it.
fn named(name: String, line: impl IntoElement, cx: &App) -> Div {
    let tokens = cx.tokens();
    v_flex()
        .flex_1()
        .min_w_0()
        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
        .child(div().text_xs().text_color(tokens.ink_muted).child(line))
}

/// A file command that failed before any transfer came of it, with why, until dismissed.
fn failure_row(calls: &Entity<Calls>, failure: &FileFailure, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let name = plain_file_name(&failure.name);
    let text = match failure.command {
        FileCommand::Offer => tr::files::offer_failed(&name, &failure.detail),
        FileCommand::Accept => tr::files::receive_failed(&name, &failure.detail),
    };
    let calls = calls.clone();
    h_flex()
        .id("files-failure")
        .test_support()
        .role(Role::Alert)
        .aria_label(text.clone())
        .items_center()
        .gap_3()
        .rounded_md()
        .bg(tokens.surface_raised)
        .px_3()
        .py_2()
        .text_sm()
        .text_color(tokens.danger)
        .child(KitIcon::new(Icon::WarningCircle).size(px(16.)).flex_none())
        .child(div().flex_1().min_w_0().child(text))
        .child(
            small("files-failure-dismiss".into(), tr::files::dismiss_failure())
                .on_click(move |_, _, cx| calls.read(cx).clear_file_failure()),
        )
        .into_any_element()
}

fn incoming_row(
    sync: &Sync,
    calls: &Entity<Calls>,
    offer: &FileOfferState,
    store: &RecordStore,
    now: u64,
    relay_mbps: Option<u32>,
    cx: &App,
) -> AnyElement {
    let name = plain_file_name(&offer.name);
    let line = format!(
        "{} · {}",
        tr::files::offered_by(figures::size(offer.size), handle(store, offer.from)),
        left(offer.expires_at_ms, now)
    );
    let (sync, calls, offer) = (sync.clone(), calls.clone(), offer.clone());
    row(format!("file-offer-{}", offer.id), Icon::ArrowDown, cx)
        .aria_label(name.clone())
        .child(named(name, line, cx))
        .child(
            small(
                format!("file-receive-{}", offer.id),
                tr::files::receive_button(),
            )
            .on_click(move |_, window, cx| {
                open_receive(&sync, &calls, &offer, relay_mbps, window, cx);
            }),
        )
        .test_support()
        .into_any_element()
}

fn own_row(calls: &Entity<Calls>, offer: &FileOfferState, now: u64, cx: &App) -> AnyElement {
    let name = plain_file_name(&offer.name);
    let line = format!(
        "{} · {}",
        figures::size(offer.size),
        left(offer.expires_at_ms, now)
    );
    let (calls, id) = (calls.clone(), offer.id);
    row(format!("file-own-{id}"), Icon::ArrowUp, cx)
        .aria_label(name.clone())
        .child(named(name, line, cx))
        .child(
            small(format!("file-withdraw-{id}"), tr::files::withdraw())
                .on_click(move |_, _, cx| calls.read(cx).withdraw_offer(id)),
        )
        .test_support()
        .into_any_element()
}

fn transfer_row(
    calls: &Entity<Calls>,
    transfer: &TransferState,
    store: &RecordStore,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let peer = handle(store, transfer.peer);
    let name = plain_file_name(&transfer.name);
    let sending = transfer.role == TransferRole::Sender;
    let live = match transfer.status {
        TransferStatus::Connecting | TransferStatus::Moving => true,
        TransferStatus::Completed
        | TransferStatus::Cancelled
        | TransferStatus::Failed
        | TransferStatus::Left
        | TransferStatus::NotPermitted => false,
    };
    let unsaved = match transfer.status {
        TransferStatus::Completed => !sending && calls.read(cx).holds_file(transfer.offer),
        TransferStatus::Connecting
        | TransferStatus::Moving
        | TransferStatus::Cancelled
        | TransferStatus::Failed
        | TransferStatus::Left
        | TransferStatus::NotPermitted => false,
    };
    let status = match transfer.status {
        TransferStatus::Connecting => tr::files::connecting(),
        TransferStatus::Moving => {
            tr::files::progress(figures::size(transfer.bytes), figures::size(transfer.size))
        }
        TransferStatus::Completed if sending || unsaved => tr::files::completed(),
        // Written where its receiver chose as it arrived.
        TransferStatus::Completed => tr::files::saved(),
        TransferStatus::Cancelled => match transfer.ended_by {
            Some(EndedBy::ThisDevice) => tr::files::cancelled_by_self(),
            Some(EndedBy::Peer) | None => tr::files::cancelled_by_peer(&peer),
        },
        TransferStatus::Failed => tr::files::failed(),
        TransferStatus::Left => tr::files::left(&peer),
        TransferStatus::NotPermitted if sending => tr::files::not_permitted_self(),
        TransferStatus::NotPermitted => tr::files::not_permitted_peer(&peer),
    };
    let mode = match transfer.mode {
        TransferMode::RelayOnly => tr::files::mode_relay(),
        TransferMode::DirectPreferred => tr::files::mode_direct(),
    };
    let route = match transfer.route {
        None => tr::files::route_pending(),
        Some(TransferRoute::Relayed) => tr::files::route_relayed(),
        Some(TransferRoute::Direct) => tr::files::route_direct(),
    };
    #[allow(clippy::cast_precision_loss)]
    let percent = if transfer.size == 0 {
        100.
    } else {
        (transfer.bytes as f64 / transfer.size as f64 * 100.).round()
    };
    let key = format!("{}-{}", transfer.offer, transfer.peer);
    let title = if sending {
        tr::files::sending_to(&name, &peer)
    } else {
        tr::files::receiving_from(&name, &peer)
    };
    let (offer, other) = (transfer.offer, transfer.peer);
    let action = {
        let calls = calls.clone();
        if live {
            small(format!("file-cancel-{key}"), tr::files::cancel_transfer())
                .on_click(move |_, _, cx| calls.read(cx).cancel_transfer(offer, other))
        } else {
            small(format!("file-dismiss-{key}"), tr::files::dismiss()).on_click(move |_, _, cx| {
                calls.update(cx, |calls, _| calls.dismiss_transfer(offer, other));
            })
        }
    };
    let muted = |id: String, text: String| {
        said(ElementId::Name(id.into()), text)
            .test_support()
            .text_xs()
            .text_color(tokens.ink_muted)
    };
    row(
        format!("file-transfer-{key}"),
        if sending {
            Icon::ArrowUp
        } else {
            Icon::ArrowDown
        },
        cx,
    )
    .aria_label(title.clone())
    .child(
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .when(live, |column| {
                #[allow(clippy::cast_possible_truncation)]
                let value = percent as f32;
                column.child(
                    Progress::new(SharedString::from(format!("file-progress-{key}")))
                        .value(value)
                        .accessibility_label(i18n::percent(value as u32)),
                )
            })
            .child(muted(format!("file-status-{key}"), status))
            .child(muted(
                format!("file-route-{key}"),
                format!(
                    "{} · {}",
                    tr::files::preferred(mode),
                    tr::files::actual(route)
                ),
            )),
    )
    .children(unsaved.then(|| {
        let calls = calls.clone();
        small(format!("file-save-{key}"), tr::files::save())
            .on_click(move |_, _, cx| calls.read(cx).save_file(offer))
    }))
    .child(action)
    .test_support()
    .into_any_element()
}

/// How an offer's receivers may get it, as its sender chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Direct,
    Relay,
}

/// A file picked to offer.
struct Picked {
    /// What the engine opens it by.
    reference: String,
    name: String,
    size: u64,
}

/// Where a file received goes.
struct Placed {
    /// What the engine writes it by.
    reference: String,
    /// The file itself, where the user saves it once it has arrived.
    held: Option<HeldFile>,
}

/// A file that could not be picked, by the name it has if it got that far, and why.
struct Unpicked {
    name: String,
    reason: String,
}

/// Offering a file to the call (`OfferFileDialog`): the file, how long the offer stands, and how
/// people who accept may receive it, which the sender must choose: directly, which could expose
/// their address, or through the relay alone, unavailable on a server that does not relay.
pub struct OfferForm {
    calls: Entity<Calls>,
    relay_mbps: Option<u32>,
    file: Option<Picked>,
    validity: u32,
    how: Option<How>,
    error: Option<String>,
}

fn open_offer(calls: &Entity<Calls>, relay_mbps: Option<u32>, window: &mut Window, cx: &mut App) {
    let form = cx.new(|_| OfferForm {
        calls: calls.clone(),
        relay_mbps,
        file: None,
        validity: DEFAULT_VALIDITY,
        how: None,
        error: None,
    });
    dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog
            .title(tr::files::offer_heading())
            .w(px(480.))
            .child(form.clone())
    });
}

impl OfferForm {
    /// Asks for the file; closing the picker without a choice keeps the one picked before.
    fn choose(&mut self, cx: &mut Context<Self>) {
        let picked = pick(self.calls.read(cx).io(), cx);
        cx.spawn(async move |form, cx| {
            let picked = picked.await;
            let _ = form.update(cx, |form, cx| {
                match picked {
                    Ok(None) => return,
                    Ok(Some(file)) => {
                        form.error = None;
                        form.file = Some(file);
                    }
                    Err(Unpicked { name, reason }) => {
                        form.error = Some(tr::files::offer_failed(name, reason));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(file), Some(how)) = (&self.file, self.how) else {
            return;
        };
        self.calls.read(cx).offer_file(
            file.reference.clone(),
            file.name.clone(),
            how == How::Direct,
            self.validity,
        );
        window.close_dialog(cx);
    }
}

/// A way a file may travel, as a radio choice with what it means beneath it.
fn choice(
    id: impl Into<ElementId>,
    label: String,
    hint_text: String,
    checked: bool,
    disabled: bool,
    pick: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    v_flex()
        .gap_0p5()
        .child(
            Radio::new(id)
                .label(label)
                .checked(checked)
                .disabled(disabled)
                .on_click(move |_, window, cx| pick(window, cx)),
        )
        .child(hint(hint_text, cx).text_xs().ps(px(24.), cx))
        .into_any_element()
}

impl Render for OfferForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let form = cx.entity().downgrade();
        let chosen: AnyElement = match &self.file {
            None => div()
                .text_sm()
                .text_color(tokens.ink_muted)
                .child(tr::files::no_file())
                .into_any_element(),
            Some(file) => h_flex()
                .id("offer-file-chosen")
                .test_support()
                .role(Role::Group)
                .aria_label(file.name.clone())
                .min_w_0()
                .gap_1()
                .items_center()
                .text_sm()
                .child(KitIcon::new(Icon::File).size(px(16.)).flex_none())
                .child(div().min_w_0().truncate().child(file.name.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_color(tokens.ink_muted)
                        .child(figures::size(file.size)),
                )
                .into_any_element(),
        };
        let validity = {
            let form = form.clone();
            Button::new("offer-validity")
                .outline()
                .label(validity_name(self.validity))
                .icon(KitIcon::new(Icon::CaretDown).small())
                .accessibility_label(tr::files::valid_for())
                .named_menu(tr::files::valid_for(), move |menu, _, _| {
                    VALIDITY_CHOICES.iter().fold(menu, |menu, seconds| {
                        let (form, seconds) = (form.clone(), *seconds);
                        menu.item(
                            gpui_kit::component::menu::PopupMenuItem::new(validity_name(seconds))
                                .on_click(move |_, _, cx| {
                                    let _ = form.update(cx, |form, cx| {
                                        form.validity = seconds;
                                        cx.notify();
                                    });
                                }),
                        )
                    })
                })
        };
        let pick = |how: How| {
            let form = form.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = form.update(cx, |form, cx| {
                    form.how = Some(how);
                    cx.notify();
                });
            }
        };
        let relay_hint = match self.relay_mbps {
            None => tr::files::relay_unavailable(),
            Some(_) => tr::files::relay_only_sender_hint(limit(self.relay_mbps)),
        };
        v_flex()
            .id("offer-file")
            .test_support()
            .gap_4()
            .child(hint(tr::files::offer_hint(), cx))
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        Button::new("offer-choose")
                            .outline()
                            .label(if self.file.is_none() {
                                tr::files::choose_file()
                            } else {
                                tr::files::change_file()
                            })
                            .on_click(cx.listener(|form, _, _, cx| form.choose(cx))),
                    )
                    .child(chosen),
            )
            .child(labelled(tr::files::valid_for().into(), validity))
            .child(
                v_flex()
                    .id("offer-how")
                    .test_support()
                    .role(Role::RadioGroup)
                    .aria_label(tr::files::sender_choice())
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::files::sender_choice()),
                    )
                    .child(choice(
                        "offer-direct",
                        tr::files::allow_direct(),
                        tr::files::allow_direct_hint(),
                        self.how == Some(How::Direct),
                        false,
                        pick(How::Direct),
                        cx,
                    ))
                    .child(choice(
                        "offer-relay",
                        tr::files::relay_only_sender(),
                        relay_hint,
                        self.how == Some(How::Relay),
                        self.relay_mbps.is_none(),
                        pick(How::Relay),
                        cx,
                    )),
            )
            .children(failed("offer-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("offer-send")
                        .primary()
                        .label(tr::files::send())
                        .disabled(self.file.is_none() || self.how.is_none())
                        .on_click(cx.listener(|form, _, window, cx| form.offer(window, cx))),
                ),
            )
    }
}

/// Accepting a file (`ReceiveFileDialog`): the receiver must choose how it travels among the
/// ways its sender and the server allow, even when there is only one, with each spelled out:
/// direct, which could expose their address to the sender, or the relay, capped to the
/// server's limit. Receive then asks where to save it, and the transfer starts once a place is
/// chosen; closing that picker leaves the offer to accept later.
pub struct ReceiveForm {
    sync: Sync,
    calls: Entity<Calls>,
    offer: FileOfferState,
    relay_mbps: Option<u32>,
    mode: Option<Receive>,
    error: Option<String>,
    /// Whether the form has closed its dialog, so it never closes another.
    closed: bool,
}

fn open_receive(
    sync: &Sync,
    calls: &Entity<Calls>,
    offer: &FileOfferState,
    relay_mbps: Option<u32>,
    window: &mut Window,
    cx: &mut App,
) {
    let name = plain_file_name(&offer.name);
    let form = cx.new(|cx| {
        // The dialog closes once the offer may no longer be taken (withdrawn, run out, its
        // sender silenced or gone), as the panel's row does.
        cx.observe_in(
            calls,
            window,
            |form: &mut ReceiveForm, calls, window, cx| {
                let files = calls.read(cx).files();
                let standing = incoming(files, &form.sync.store(), now_ms())
                    .iter()
                    .any(|offer| offer.id == form.offer.id);
                if !standing {
                    form.close(window, cx);
                }
            },
        )
        .detach();
        ReceiveForm {
            sync: sync.clone(),
            calls: calls.clone(),
            offer: offer.clone(),
            relay_mbps,
            mode: None,
            error: None,
            closed: false,
        }
    });
    dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog
            .title(tr::files::receive_heading(&name))
            .w(px(480.))
            .child(form.clone())
    });
}

impl ReceiveForm {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.closed {
            self.closed = true;
            window.close_dialog(cx);
        }
    }

    fn receive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = self.mode else {
            return;
        };
        let mode = match mode {
            Receive::DirectPreferred => TransferMode::DirectPreferred,
            Receive::RelayOnly => TransferMode::RelayOnly,
        };
        let name = safe_file_name(&plain_file_name(&self.offer.name));
        let placed = place(name, self.calls.read(cx).io(), cx);
        cx.spawn_in(window, async move |form, cx| {
            let placed = placed.await;
            let _ = form.update_in(cx, |form, window, cx| match placed {
                Ok(Some(place)) => form.accept(place, mode, window, cx),
                // Closing the picker without choosing leaves the offer to accept later.
                Ok(None) => {}
                Err(reason) => {
                    form.error = Some(tr::files::receive_failed(
                        plain_file_name(&form.offer.name),
                        reason,
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn accept(
        &mut self,
        place: Placed,
        mode: TransferMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offer = self.offer.id;
        self.calls.update(cx, |calls, _| {
            calls.accept_offer(offer, mode, place.reference, place.held);
        });
        self.close(window, cx);
    }
}

impl Render for ReceiveForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sender = handle(&self.sync.store(), self.offer.from);
        let modes = receive_modes(self.offer.allow_direct, self.relay_mbps);
        let form = cx.entity().downgrade();
        let pick = |mode: Receive| {
            let form = form.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = form.update(cx, |form, cx| {
                    form.mode = Some(mode);
                    cx.notify();
                });
            }
        };
        let choices: Vec<AnyElement> = modes
            .iter()
            .map(|mode| match mode {
                Receive::DirectPreferred => choice(
                    "receive-direct",
                    tr::files::direct_preferred(),
                    match self.relay_mbps {
                        None => tr::files::direct_preferred_no_relay_hint(&sender),
                        Some(_) => tr::files::direct_preferred_hint(&sender),
                    },
                    self.mode == Some(Receive::DirectPreferred),
                    false,
                    pick(Receive::DirectPreferred),
                    cx,
                ),
                Receive::RelayOnly => choice(
                    "receive-relay",
                    tr::files::relay_only(),
                    tr::files::relay_only_hint(&sender, limit(self.relay_mbps)),
                    self.mode == Some(Receive::RelayOnly),
                    false,
                    pick(Receive::RelayOnly),
                    cx,
                ),
            })
            .collect();
        let small_hint = |text: String| hint(text, cx).text_xs();
        v_flex()
            .id("receive-file")
            .test_support()
            .gap_4()
            .child(hint(
                tr::files::receive_from(figures::size(self.offer.size), &sender),
                cx,
            ))
            .child(
                v_flex()
                    .id("receive-how")
                    .test_support()
                    .role(Role::RadioGroup)
                    .aria_label(tr::files::receiver_choice())
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::files::receiver_choice()),
                    )
                    .children(choices),
            )
            .when(modes.len() == 1, |form| {
                form.child(small_hint(tr::files::only_option()))
            })
            .when(can_place(self.calls.read(cx).io()), |form| {
                form.child(small_hint(tr::files::choose_where()))
            })
            .child(small_hint(tr::files::no_resume()))
            .children(failed("receive-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("receive-accept")
                        .primary()
                        .label(tr::files::receive())
                        .disabled(self.mode.is_none())
                        .on_click(cx.listener(|form, _, window, cx| form.receive(window, cx))),
                ),
            )
    }
}
