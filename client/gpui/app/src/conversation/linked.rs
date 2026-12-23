//! The messages a message links to, each drawn beneath it for reference (`LinkedMessages`,
//! `EmbeddedMessage.tsx`): who wrote it and when, with the way to it, then its text, files, and
//! link cards, and nothing to act on; one deleted, or not the reader's to see, says so instead,
//! and one by someone the reader blocked shows none of what it says.
//! What a link finds comes with the history the message was read in, and for a message that
//! arrived or was edited since, from a read of its links (`Sync::ensure_links`).

use super::Conversation;
use crate::attachments::{self, MediaDrawing, MessageMenu, OnMedia};
use crate::avatar::{AvatarSize, avatar};
use crate::blocking::hidden_message;
use crate::fonts::Tracking as _;
use crate::icons::Icon;
use crate::link_cards::{self, CardDrawing};
use crate::markdown::{self, Drawing};
use crate::replies::person_name;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::LinkedState;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::route::Destination;
use aspen_client_core::store::{Missing, RecordStore};
use aspen_wire::message_enum::Message;
use aspen_wire::{CommunityId, MessageId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{Icon as KitIcon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// The most an embedded message is drawn across (`max-w-lg`).
const WIDEST: Rems = rems(32.);

/// The width of the accent's bar at a frame's start, in logical pixels (`border-s-4`).
const BAR: f32 = 4.;

impl Conversation {
    /// What `message` links to, one frame for each link.
    pub(super) fn linked_messages(
        &self,
        message: &Message,
        store: &RecordStore,
        cx: &App,
    ) -> Vec<AnyElement> {
        let mut asked = false;
        message
            .linked_messages
            .iter()
            .map(|id| match store.linked_message(*id) {
                None if store.missing(Missing::Link(*id)) => {
                    notice(*id, tr::reports::embed_unavailable(), cx)
                }
                None => {
                    if !asked {
                        self.sync.ensure_links(message.id);
                        asked = true;
                    }
                    skeleton(*id, cx)
                }
                Some(link) => match (link.state, store.message(*id)) {
                    // A state this build cannot read is taken as one the reader cannot follow.
                    (LinkedState::Unavailable | LinkedState::Unrecognized, _) => {
                        notice(*id, tr::reports::embed_unavailable(), cx)
                    }
                    (LinkedState::Deleted, _) | (LinkedState::Available, None) => {
                        notice(*id, tr::reports::embed_deleted(), cx)
                    }
                    (LinkedState::Available, Some(linked)) => {
                        self.embedded(linked, link.community, store, cx)
                    }
                },
            })
            .collect()
    }

    /// `linked` as `EmbeddedMessage` draws it, placed in `community` (`None` for a DM's).
    fn embedded(
        &self,
        linked: &Message,
        community: Option<CommunityId>,
        store: &RecordStore,
        cx: &App,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let id = linked.id;
        let author = store.user(linked.author);
        let name = person_name(linked.author, community, store).unwrap_or_else(tr::unknown_user);
        let picture = avatar(
            &name,
            author.and_then(|author| author.icon),
            AvatarSize::Sm,
            &self.sync,
            cx,
        );
        let badge = author.and_then(|author| {
            if author.bot {
                Some(tr::bots::badge())
            } else if author.system {
                Some(tr::system::badge())
            } else {
                None
            }
        });
        let sent = i18n::date_time(self.io.local_time(linked.timestamp.timestamp_millis()));
        let destination = Destination::Channel {
            community,
            channel: linked.channel_id,
            message: Some(id),
            thread: None,
        };
        let navigate = self.navigate.clone();
        let jump = h_flex()
            .id(SharedString::from(format!("jump-{id}")))
            .gap_1()
            .cursor_pointer()
            .text_xs()
            .text_color(tokens.ink_faint)
            .hover(|style| style.underline())
            .test_support()
            .role(Role::Link)
            .aria_label(tr::reports::jump_to_message())
            .tab_index(0)
            .on_click(move |_, window, cx| navigate(destination.clone(), window, cx))
            .child(sent)
            .child(KitIcon::new(Icon::ArrowSquareOut).size(px(12.)));
        let head = h_flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_0p5()
            .child(picture)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .when_some(
                        crate::manage::colors::name_color(&self.sync, linked.author, community, cx),
                        |name, color| name.text_color(color),
                    )
                    .child(name),
            )
            .children(badge.map(|badge| badge_mark(badge, cx)))
            .child(jump);
        if store.silenced(linked.author) {
            return frame(inner().child(head).child(hidden_message(cx)), cx).into_any_element();
        }
        let drawing = Drawing {
            message: id,
            store,
            community,
            hosts: &self.hosts,
            revealed: &self.revealed,
            on_click: self.on_click.clone(),
            sync: Some(&self.sync),
            loopback: self.loopback,
            text: self.text,
            mentions: &linked.mentions,
            channel: Some(linked.channel_id),
            pointed: None,
            selectable: !crate::layout::touch_only(),
            links: markdown::vouched(store, linked.author),
        };
        let media = attachments::contents(linked, store, Some(&self.sync), self.loopback);
        let text = (!media.picture_only)
            .then(|| markdown::body(&self.document(linked), &linked.content, &drawing, cx));
        let column = self.metrics.map_or(f32::MAX, |metrics| metrics.embedded);
        let this = self.this.clone();
        let on_media: OnMedia = Rc::new(move |action, window, cx| {
            let _ = this.update(cx, |conversation, cx| {
                conversation.media(id, action, window, cx)
            });
        });
        let no_actions: MessageMenu = Rc::new(|menu| menu);
        let (no_files, no_cards, no_players) = (HashSet::new(), HashSet::new(), HashMap::new());
        let files = attachments::draw(
            &MediaDrawing {
                message: linked,
                io: &self.io,
                column,
                revealed: self.revealed_files.get(&id).unwrap_or(&no_files),
                may_remove: false,
                on_media,
                message_menu: no_actions,
                more_actions: None,
                waits: &self.waits,
                ids: crate::copy_id::on(&self.sync),
                #[cfg(calls)]
                owner: self.this.clone().into(),
                #[cfg(calls)]
                output: crate::sounds::media_output(&self.sync),
            },
            &media,
            cx,
        );
        let (on_reveal, on_play) = self.card_callbacks(id);
        let cards = link_cards::cards(
            &CardDrawing {
                message: id,
                column,
                revealed: self.revealed_cards.get(&id).unwrap_or(&no_cards),
                on_reveal,
                playing: self.players.get(&id).unwrap_or(&no_players),
                on_play,
                waits: &self.waits,
            },
            &media.cards,
            cx,
        );
        frame(
            inner()
                .child(head)
                .children(text)
                .children(files)
                .when(!cards.is_empty(), |body| {
                    body.child(v_flex().gap_1().children(cards))
                }),
            cx,
        )
        .into_any_element()
    }
}

/// The width a linked message's pictures and cards are drawn within, in a message body
/// `body` logical pixels wide: the frame's, less its bar, border, and padding.
pub(super) fn column(body: f32, rem: Pixels) -> f32 {
    let frame = body.min(f32::from(WIDEST.to_pixels(rem)));
    let padding = f32::from(rems(1.).to_pixels(rem));
    (frame - BAR - 2. - padding).max(1.)
}

/// Whether `message` links to `linked`, so that its row draws what is found there.
pub(super) fn links_to(message: &Message, linked: MessageId) -> bool {
    message.linked_messages.contains(&linked)
}

/// The frame every message shown inside another is drawn in: a raised panel with the accent's
/// bar at its start, around `inner`.
fn frame(inner: Div, cx: &App) -> Div {
    let tokens = cx.tokens();
    h_flex()
        .flex_row_dir(cx)
        .items_stretch()
        .mt_1()
        .max_w(WIDEST)
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(tokens.line)
        .bg(tokens.surface_raised)
        .text_sm()
        .child(
            div()
                .flex_none()
                .w(px(BAR))
                .bg(Hsla::from(tokens.accent).opacity(0.4)),
        )
        .child(inner)
}

/// The column inside a frame.
fn inner() -> Div {
    v_flex().flex_1().min_w_0().gap_1().p_2()
}

/// A line where the message `link` finds would be, saying why it is not (`EmbedNotice`).
fn notice(link: MessageId, text: String, cx: &App) -> AnyElement {
    frame(
        inner()
            .italic()
            .text_color(cx.tokens().ink_faint)
            .child(text.clone()),
        cx,
    )
    .id(SharedString::from(format!("linked-notice-{link}")))
    .test_support()
    .role(Role::Paragraph)
    .aria_label(text)
    .into_any_element()
}

/// Stands in for the message `link` finds while what is there is read (`EmbedSkeleton`).
fn skeleton(link: MessageId, cx: &App) -> AnyElement {
    frame(
        inner()
            .child(waiting::skeleton().h(px(14.)).w(relative(1. / 3.)))
            .child(waiting::skeleton().h(px(14.)).w(relative(0.75))),
        cx,
    )
    .id(SharedString::from(format!("linked-loading-{link}")))
    .role(Role::Status)
    .aria_label(tr::reports::embed_loading())
    .aria_busy(true)
    .into_any_element()
}

/// The mark beside a bot's or the system account's name (`BotBadge`, `SystemBadge`).
fn badge_mark(text: String, cx: &App) -> Div {
    let tokens = cx.tokens();
    div()
        .px_1()
        .rounded_sm()
        .bg(tokens.accent_soft)
        .text_color(tokens.accent_strong)
        .text_size(px(10.))
        .line_height(relative(1.))
        .font_weight(FontWeight::SEMIBOLD)
        .tracking_wide()
        .child(text.to_uppercase())
}
