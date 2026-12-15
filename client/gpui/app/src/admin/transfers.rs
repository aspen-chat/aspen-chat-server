//! The File transfers tab (`FileTransferLog.tsx`): the record of files offered in calls, newest
//! first, a page at a time: who offered what, by name and size, and who received it, how, and how
//! it ended, of everyone or only of the person chosen, as sender or receiver. The files never
//! reach the server.

use super::parts::{
    Cell, CursorLog, Head, LoadPage, TableShape, Width, note, read_failed, section, table,
};
use super::user_picker::AdminUserPicker;
use crate::copy_id::{self, CopyIdButton, IdThing};
use crate::theme::ActiveTokens as _;
use aspen_client_api::{FileOfferEntry, FileTransferEntry, FileTransferMode, FileTransferOutcome};
use aspen_client_core::i18n::{self, figures, tr};
use aspen_client_core::identity::handle_of;
use aspen_client_core::media::plain_file_name;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::UserId;
use futures::FutureExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, Sizable as _, v_flex};
use gpui_kit::*;
use std::rc::Rc;

const ID: &str = "admin-file-transfers";

pub struct Transfers {
    sync: Sync,
    io: Io,
    person: Option<UserId>,
    picker: Entity<AdminUserPicker>,
    log: CursorLog<FileOfferEntry>,
    load: LoadPage<FileOfferEntry>,
}

fn log_of(view: &mut Transfers) -> &mut CursorLog<FileOfferEntry> {
    &mut view.log
}

fn loader(sync: &Sync, person: Option<UserId>) -> LoadPage<FileOfferEntry> {
    let sync = sync.clone();
    Rc::new(move |cursor| {
        let sync = sync.clone();
        async move { sync.file_transfer_log(cursor, person).await }.boxed_local()
    })
}

fn mode_name(mode: FileTransferMode) -> String {
    match mode {
        FileTransferMode::DirectPreferred => tr::admin::transfer_modes::direct_preferred(),
        // A mode this build does not know is told as the stricter, the relay's.
        FileTransferMode::RelayOnly | FileTransferMode::Unrecognized => {
            tr::admin::transfer_modes::relay_only()
        }
    }
}

fn outcome_name(outcome: Option<FileTransferOutcome>) -> String {
    match outcome {
        None => tr::admin::transfer_outcomes::underway(),
        Some(FileTransferOutcome::Completed) => tr::admin::transfer_outcomes::completed(),
        Some(FileTransferOutcome::Cancelled) => tr::admin::transfer_outcomes::cancelled(),
        // An end this build does not know is told as a failure, never as a success.
        Some(FileTransferOutcome::Failed | FileTransferOutcome::Unrecognized) => {
            tr::admin::transfer_outcomes::failed()
        }
        Some(FileTransferOutcome::Left) => tr::admin::transfer_outcomes::left(),
        Some(FileTransferOutcome::NotPermitted) => tr::admin::transfer_outcomes::not_permitted(),
    }
}

impl Transfers {
    pub fn new(sync: Sync, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = cx.entity().downgrade();
        let picker = cx.new(|cx| {
            AdminUserPicker::new(
                sync.clone(),
                tr::admin::file_transfers_of(),
                tr::admin::file_transfers_of_anyone(),
                Rc::new(move |person, _, cx| {
                    let _ = view.update(cx, |view, cx| view.choose(person, cx));
                }),
                window,
                cx,
            )
        });
        let load = loader(&sync, None);
        let mut view = Transfers {
            sync,
            io,
            person: None,
            picker,
            log: CursorLog::default(),
            load,
        };
        view.reload(cx);
        view
    }

    fn choose(&mut self, person: Option<UserId>, cx: &mut Context<Self>) {
        self.person = person;
        self.load = loader(&self.sync, person);
        self.reload(cx);
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let (sync, load) = (self.sync.clone(), self.load.clone());
        self.log.reload(cx, &sync, log_of, &load);
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        let (sync, load) = (self.sync.clone(), self.load.clone());
        self.log.more(cx, &sync, log_of, &load);
    }

    /// Someone by their handle, once their record is read (`PersonName` with `handle`).
    fn handle(&self, user: Option<UserId>) -> String {
        user.and_then(|user| self.sync.store().user(user).map(handle_of))
            .unwrap_or_else(|| "…".to_owned())
    }

    fn receiver(&self, transfer: &FileTransferEntry) -> String {
        tr::admin::receiver_line(
            self.handle(transfer.receiver),
            mode_name(transfer.mode),
            outcome_name(transfer.outcome),
        )
    }

    fn row(&self, entry: &FileOfferEntry, wizard: bool, cx: &App) -> (ElementId, Vec<Cell>) {
        let tokens = cx.tokens();
        let key = entry.id.to_string();
        let name = plain_file_name(&entry.file_name);
        let size = figures::bytes(u64::try_from(entry.file_size).unwrap_or(0));
        let file = v_flex().child(div().child(name.clone())).child(
            div()
                .text_xs()
                .text_color(tokens.ink_muted)
                .child(size.clone()),
        );
        let receivers = if entry.transfers.is_empty() {
            Cell::text(tr::admin::no_receivers())
        } else {
            let lines: Vec<String> = entry
                .transfers
                .iter()
                .map(|transfer| self.receiver(transfer))
                .collect();
            let said = lines.join("; ");
            Cell::labelled(
                v_flex()
                    .gap_0p5()
                    .children(lines.into_iter().map(|line| div().child(line))),
                said,
            )
        };
        let mut cells = vec![
            Cell::text(i18n::date_time(
                self.io.local_time(entry.offered_at.timestamp_millis()),
            )),
            Cell::text(self.handle(entry.sender)),
            Cell::labelled(file, format!("{name}, {size}")),
            receivers,
        ];
        if wizard {
            cells.push(Cell::element(CopyIdButton::new(
                SharedString::from(format!("{ID}-copy-{key}")),
                entry.id,
                IdThing::FileOffer,
            )));
        }
        (ElementId::Name(format!("{ID}-row-{key}").into()), cells)
    }
}

impl Render for Transfers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wizard = copy_id::on(&self.sync);
        let log = &self.log;
        let empty = !log.loading && log.entries.is_empty() && log.error.is_none();
        let error = log.error.clone().map(|error| {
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
        let body = if empty {
            note(format!("{ID}-none"), tr::admin::no_file_transfers(), cx)
        } else {
            let mut heads = vec![
                Head::text(tr::admin::log_when(), Width::Fixed(176.)),
                Head::text(tr::admin::log_who(), Width::Share(1.)),
                Head::text(tr::admin::log_file(), Width::Share(1.5)),
                Head::text(tr::admin::log_receivers(), Width::Share(2.)),
            ];
            if wizard {
                heads.push(Head::text(tr::bots::id_column(), Width::Fixed(64.)));
            }
            let rows = log
                .entries
                .iter()
                .map(|entry| self.row(entry, wizard, cx))
                .collect();
            table(
                TableShape {
                    id: SharedString::from(format!("{ID}-table")),
                    label: tr::admin::file_transfers(),
                    heads,
                    dimmed: log.loading && !log.entries.is_empty(),
                    skeleton_rows: if log.loading && log.entries.is_empty() {
                        5
                    } else {
                        0
                    },
                },
                rows,
                cx,
            )
        };
        let more = log.has_more().then(|| {
            Button::new(SharedString::from(format!("{ID}-more")))
                .outline()
                .small()
                .label(tr::admin::show_more())
                .disabled(log.loading)
                .on_click(cx.listener(|view, _: &ClickEvent, _, cx| view.more(cx)))
        });
        section(
            ID,
            tr::admin::file_transfers(),
            Some(tr::admin::file_transfers_hint()),
            cx,
        )
        .child(self.picker.clone())
        .children(error)
        .child(body)
        .children(more.map(|more| div().flex().child(more)))
    }
}
