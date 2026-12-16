//! The moderation log (`ModerationLog.tsx`), newest first, a page at a time: each use of Moderate
//! any community that a community's own permissions would not have allowed, and every reading of
//! a DM by someone not in it, which is how the deployment's administrators oversee its
//! moderators. Everything an entry names is shown by name, from what the server resolved
//! (`details`): people as chips that open their cards, communities, channels, DMs, and messages
//! as links while they stand, and the names of those since deleted; only what no name was found
//! for shows as its id.

use super::parts::{
    Cell, CursorLog, Head, LoadPage, TableShape, Width, note, read_failed, section,
};
use crate::copy_id::{self, CopyIdButton, IdThing};
use crate::fonts::CodeFont;
use crate::navigate::Navigate;
use crate::person_chip::person_chip;
use crate::profile_card::Place;
use crate::spoken;
use crate::theme::ActiveTokens as _;
use aspen_client_api::{ActorKind, LoggedChannel, LoggedMessage, ModerationEntry};
use aspen_client_core::admin::{action_name, actor_kind_of};
use aspen_client_core::i18n::{self, Key, Part, Value, tr};
use aspen_client_core::route::Destination;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::channel::ChannelType;
use aspen_wire::{ChannelId, CommunityId, UserId};
use futures::FutureExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, Sizable as _, v_flex};
use gpui_kit::*;
use std::rc::Rc;

const ID: &str = "admin-moderation";

pub struct ModerationLog {
    sync: Sync,
    io: Io,
    navigate: Navigate,
    log: CursorLog<ModerationEntry>,
    load: LoadPage<ModerationEntry>,
}

fn log_of(view: &mut ModerationLog) -> &mut CursorLog<ModerationEntry> {
    &mut view.log
}

impl ModerationLog {
    pub fn new(sync: Sync, io: Io, navigate: Navigate, cx: &mut Context<Self>) -> Self {
        let load: LoadPage<ModerationEntry> = {
            let sync = sync.clone();
            Rc::new(move |cursor| {
                let sync = sync.clone();
                async move { sync.moderation_log(cursor).await }.boxed_local()
            })
        };
        let mut view = ModerationLog {
            sync,
            io,
            navigate,
            log: CursorLog::default(),
            load,
        };
        let (sync, load) = (view.sync.clone(), view.load.clone());
        view.log.reload(cx, &sync, log_of, &load);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let (sync, load) = (self.sync.clone(), self.load.clone());
        self.log.reload(cx, &sync, log_of, &load);
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        let (sync, load) = (self.sync.clone(), self.load.clone());
        self.log.more(cx, &sync, log_of, &load);
    }

    fn row(&self, entry: &ModerationEntry, wizard: bool, cx: &App) -> (ElementId, Vec<Cell>) {
        let key = entry.id.to_string();
        let at = self.io.local_time(entry.at.timestamp_millis());
        let action = action_name(&entry.action);
        let mut cells = vec![
            Cell::text(i18n::date_time(at)),
            Cell::element(self.actor(entry, cx)),
            Cell::element(
                v_flex()
                    .min_w_0()
                    .items_start()
                    .child(words(format!("log-action-{key}"), action))
                    .children(self.subject(entry, cx).map(|subject| {
                        div()
                            .text_sm()
                            .text_color(cx.tokens().ink_muted)
                            .child(subject)
                    })),
            ),
            Cell::element(self.place(entry, cx)),
        ];
        if wizard {
            cells.push(Cell::element(CopyIdButton::new(
                SharedString::from(format!("{ID}-copy-{key}")),
                entry.id,
                IdThing::LogEntry,
            )));
        }
        (ElementId::Name(format!("{ID}-row-{key}").into()), cells)
    }

    /// Who took the action: a person, an operator from the terminal, or an account since gone.
    fn actor(&self, entry: &ModerationEntry, cx: &App) -> AnyElement {
        match actor_kind_of(entry.actor_kind, entry.actor, &entry.action) {
            ActorKind::User => match entry.actor {
                Some(actor) => self.person(format!("log-actor-{}", entry.id), actor, None, cx),
                None => words(
                    format!("log-actor-{}", entry.id),
                    tr::admin::log_account_gone(),
                ),
            },
            ActorKind::Operator => {
                words(format!("log-actor-{}", entry.id), tr::admin::log_operator())
            }
            ActorKind::DeletedAccount | ActorKind::Unrecognized => words(
                format!("log-actor-{}", entry.id),
                tr::admin::log_account_gone(),
            ),
        }
    }

    /// Someone the log names: a chip that opens their card once their record is read, and their
    /// id until then, or when it cannot be.
    fn person(
        &self,
        id: impl Into<SharedString>,
        user: UserId,
        community: Option<CommunityId>,
        cx: &App,
    ) -> AnyElement {
        if self.sync.store().user(user).is_some() {
            let place = Place {
                community,
                channel: None,
            };
            // A row of its own, so the chip is as wide as the name rather than the cell.
            div()
                .flex()
                .child(person_chip(
                    ElementId::Name(id.into()),
                    user,
                    place,
                    &self.sync,
                    cx,
                ))
                .into_any_element()
        } else {
            bare_id(id.into(), user.0.to_string(), cx)
        }
    }

    /// What else it was done to, beyond the place: a person, a message, and what was taken from
    /// it.
    fn subject(&self, entry: &ModerationEntry, cx: &App) -> Option<AnyElement> {
        let details = &entry.details;
        let row = entry.id;
        if let Some(message) = &details.message {
            let (key, values): (Key, Vec<(&str, Value)>) = match (
                &details.emoji,
                details.user,
                &details.attachment,
                &details.write_in,
            ) {
                (Some(emoji), Some(_), _, _) => (
                    tr::admin::LOG_SUBJECT_REACTION,
                    vec![("emoji", Value::text(emoji)), ("name", Value::Slot)],
                ),
                (_, _, Some(file), _) => (
                    tr::admin::LOG_SUBJECT_ATTACHMENT,
                    vec![("file", Value::text(file))],
                ),
                (_, _, _, Some(text)) => (
                    tr::admin::LOG_SUBJECT_WRITE_IN,
                    vec![("text", Value::text(text))],
                ),
                _ => (tr::admin::LOG_SUBJECT_MESSAGE, Vec::new()),
            };
            let mut values = values;
            values.push(("message", Value::Slot));
            values.push(("author", Value::Slot));
            let parts = i18n::parts(key, &values).into_iter().enumerate();
            let pieces = parts.map(|(at, part)| match part {
                Part::Text(text) => words(format!("log-subject-{row}-{at}"), text),
                Part::Slot(name) => match (name.as_str(), details.user) {
                    ("message", _) => self.message(entry, message, cx),
                    ("author", _) => self.person(
                        format!("log-author-{row}"),
                        message.author,
                        entry.community,
                        cx,
                    ),
                    ("name", Some(user)) => {
                        self.person(format!("log-reactor-{row}"), user, entry.community, cx)
                    }
                    // A slot the template does not name is left as written, as `format` does.
                    _ => words(format!("log-subject-{row}-{at}"), format!("{{{name}}}")),
                },
            });
            return Some(words_and(pieces, cx));
        }
        if let Some(user) = details.user {
            return Some(self.person(
                format!("log-subject-person-{row}"),
                user,
                entry.community,
                cx,
            ));
        }
        if let Some(name) = &details.renamed_to {
            return Some(words(
                format!("log-renamed-{row}"),
                tr::admin::log_renamed_to(name),
            ));
        }
        entry
            .subject
            .clone()
            .map(|subject| bare_id(format!("log-subject-{row}").into(), subject, cx))
    }

    /// A message the log names: a link to it in its channel, or words saying it was deleted.
    fn message(&self, entry: &ModerationEntry, message: &LoggedMessage, cx: &App) -> AnyElement {
        if message.deleted {
            return words(
                format!("log-message-{}", entry.id),
                tr::admin::log_deleted_message(),
            );
        }
        let destination = Destination::Channel {
            community: entry.community,
            channel: message.channel,
            message: Some(message.id),
            thread: None,
        };
        self.link(
            format!("log-message-{}", entry.id),
            tr::admin::log_message(),
            destination,
            cx,
        )
    }

    /// Where it was done: the community and the channel, each a link while it stands and its
    /// name, marked deleted, once it does not; a DM is named by its people.
    fn place(&self, entry: &ModerationEntry, cx: &App) -> AnyElement {
        let details = &entry.details;
        let mut parts: Vec<AnyElement> = Vec::new();
        if let Some(community) = entry.community {
            parts.push(match &details.community {
                None => bare_id(
                    format!("log-community-{}", entry.id).into(),
                    community.0.to_string(),
                    cx,
                ),
                Some(logged) if logged.deleted => words(
                    format!("log-community-{}", entry.id),
                    tr::admin::log_deleted(&logged.name),
                ),
                Some(logged) => self.link(
                    format!("log-community-{}-{}", entry.id, community.0),
                    logged.name.clone(),
                    Destination::Community(community),
                    cx,
                ),
            });
        }
        if let Some(channel) = entry.channel {
            parts.push(match &details.channel {
                None => bare_id(
                    format!("log-channel-{}", entry.id).into(),
                    channel.0.to_string(),
                    cx,
                ),
                Some(logged) => {
                    let gone = details.community.as_ref().is_some_and(|c| c.deleted);
                    self.channel(entry, channel, logged, gone, cx)
                }
            });
        }
        let tokens = cx.tokens();
        let pieces = parts.into_iter().enumerate().flat_map(|(at, part)| {
            let separator = (at > 0).then(|| {
                div()
                    .px_1()
                    .text_color(tokens.ink_faint)
                    .child("›")
                    .into_any_element()
            });
            separator.into_iter().chain(std::iter::once(part))
        });
        words_and(pieces, cx)
    }

    /// A channel or DM the log names; `gone` when its community is deleted, taking it along.
    fn channel(
        &self,
        entry: &ModerationEntry,
        id: ChannelId,
        channel: &LoggedChannel,
        gone: bool,
        cx: &App,
    ) -> AnyElement {
        let dm = match channel.ty {
            ChannelType::Dm => Some(tr::admin::LOG_DM),
            ChannelType::GroupDm => Some(tr::admin::LOG_GROUP_DM),
            ChannelType::Text
            | ChannelType::Voice
            | ChannelType::Thread
            | ChannelType::Plugin
            | ChannelType::Unrecognized => None,
        };
        let destination = Destination::Channel {
            community: entry.community,
            channel: id,
            message: None,
            thread: None,
        };
        let Some(key) = dm else {
            let name = format!("#{}", channel.name);
            if channel.deleted || gone {
                return words(
                    format!("log-channel-{}", entry.id),
                    tr::admin::log_deleted(name),
                );
            }
            return self.link(
                format!("log-channel-{}-{}", entry.id, id.0),
                name,
                destination,
                cx,
            );
        };
        let row = entry.id;
        let mut pieces: Vec<AnyElement> = Vec::new();
        if !channel.deleted && !gone {
            // A DM is named by chips that open cards, so the link is the word before them.
            pieces.push(self.link(
                format!("log-dm-{}-{}", entry.id, id.0),
                tr::admin::log_open_dm(),
                destination,
                cx,
            ));
            pieces.push(div().child(" ").into_any_element());
        }
        for (at, part) in i18n::parts(key, &[("people", Value::Slot)])
            .into_iter()
            .enumerate()
        {
            match part {
                Part::Text(text) => pieces.push(words(format!("log-dm-{row}-{at}"), text)),
                Part::Slot(_) => {
                    for (at, user) in channel.recipients.iter().enumerate() {
                        if at > 0 {
                            pieces.push(div().child(", ").into_any_element());
                        }
                        let id = SharedString::from(format!("log-dm-person-{row}-{at}"));
                        pieces.push(self.person(id, *user, None, cx));
                    }
                }
            }
        }
        words_and(pieces, cx)
    }

    /// Text that opens `destination` in the app.
    fn link(
        &self,
        id: impl Into<SharedString>,
        text: impl Into<SharedString>,
        destination: Destination,
        cx: &App,
    ) -> AnyElement {
        let text = text.into();
        let navigate = self.navigate.clone();
        div()
            .id(ElementId::Name(id.into()))
            .cursor_pointer()
            .text_color(cx.tokens().accent)
            .underline()
            .test_support()
            .role(Role::Link)
            .aria_label(text.clone())
            .tab_index(0)
            .on_click(move |_, window, cx| navigate(destination.clone(), window, cx))
            .child(text)
            .into_any_element()
    }
}

/// Text of a line the log draws, read by assistive technology; what is only spaces is laid out
/// and not read.
fn words(id: String, text: impl Into<SharedString>) -> AnyElement {
    let text = text.into();
    if text.trim().is_empty() {
        return div().child(text).into_any_element();
    }
    let said = SharedString::from(text.trim().to_owned());
    div()
        .id(ElementId::Name(id.into()))
        .test_support()
        .role(Role::Label)
        .aria_label(said)
        .child(text)
        .into_any_element()
}

/// The last resort, an id no name could be found for.
fn bare_id(element: SharedString, id: String, cx: &App) -> AnyElement {
    spoken::said(element, id)
        .code_font(cx)
        .text_xs()
        .test_support()
        .into_any_element()
}

/// Pieces of one line, laid one after another in the reading direction and wrapping between
/// them.
fn words_and(pieces: impl IntoIterator<Item = AnyElement>, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_baseline()
        .whitespace_normal()
        .children(pieces)
        .into_any_element()
}

impl Render for ModerationLog {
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
            note(format!("{ID}-none"), tr::admin::no_moderation(), cx)
        } else {
            let mut heads = vec![
                Head::text(tr::admin::log_when(), Width::Fixed(176.)),
                Head::text(tr::admin::log_who(), Width::Share(1.)),
                Head::text(tr::admin::log_what(), Width::Share(2.)),
                Head::text(tr::admin::log_where(), Width::Share(1.5)),
            ];
            if wizard {
                heads.push(Head::text(tr::bots::id_column(), Width::Fixed(64.)));
            }
            let rows = log
                .entries
                .iter()
                .map(|entry| self.row(entry, wizard, cx))
                .collect();
            super::parts::table(
                TableShape {
                    id: SharedString::from(format!("{ID}-table")),
                    label: tr::admin::moderation_log(),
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
            tr::admin::moderation_log(),
            Some(tr::admin::moderation_log_hint()),
            cx,
        )
        .children(error)
        .child(body)
        .children(more.map(|more| div().flex().child(more)))
    }
}
