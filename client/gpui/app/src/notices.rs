//! The system messages drawn as notices rather than as someone's message (`NoticeRow` in
//! `MessageItem.tsx`): a DM call's record and a missed call (`CallNotice.tsx`), someone joining
//! (`JoinNotice.tsx`), a community becoming large (`CommunityGrewNotice.tsx`), and a poll's
//! closing (`PollClosedNotice.tsx`). Each is an icon and a line of the app's own words in the
//! reader's language, people named as chips that open their cards; the conversation draws it
//! alone, under no header and with no actions.

use crate::icons::{Icon, Weight};
use crate::person_chip::{name_in, person_chip};
use crate::profile_card::Place;
use crate::replies::OnJump;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::i18n::{self, Key, Part, Value, tr};
use aspen_client_core::identity::shown_name;
use aspen_client_core::notices::{call_record, growth_text};
use aspen_client_core::polls::outcome_text;
use aspen_client_core::store::{Missing, RecordStore};
use aspen_client_core::sync::Sync;
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::{Message, Poll};
use aspen_wire::{CommunityId, PollId, UserId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{Icon as KitIcon, h_flex};
use gpui_kit::*;

/// How large a notice's icon is drawn.
const GLYPH: Pixels = px(18.);

/// What `message` shows as a notice, or `None` for a message drawn as its author's. A poll's
/// closing that names no poll is drawn as a message, its text the deployment's.
pub fn notice(
    message: &Message,
    community: Option<CommunityId>,
    sync: &Sync,
    on_jump: &OnJump,
    cx: &App,
) -> Option<AnyElement> {
    let tokens = cx.tokens();
    let glyph = |icon: Icon| KitIcon::new(icon).size(GLYPH);
    let (icon, line) = match message.kind {
        MessageKind::Call => (
            glyph(Icon::Phone),
            said(
                "notice-words",
                call_record(&plain_name(message.author, sync), message.call_seconds),
            ),
        ),
        MessageKind::MissedCall => (
            KitIcon::new(Icon::X.weight(Weight::Bold))
                .size(GLYPH)
                .text_color(tokens.danger),
            naming(tr::voice::MISSED_CALL, message, community, sync, cx),
        ),
        MessageKind::MemberJoined => (
            glyph(Icon::SignIn),
            naming(tr::MEMBER_JOINED, message, community, sync, cx),
        ),
        MessageKind::CommunityGrew => {
            let name = community
                .and_then(|community| {
                    sync.store()
                        .community(community)
                        .map(|held| held.name.clone())
                })
                .unwrap_or_else(tr::community_grew::this_community);
            (
                glyph(Icon::UsersThree),
                said("notice-words", growth_text(message.growth.as_ref(), &name)),
            )
        }
        MessageKind::PollClosed => (
            glyph(Icon::ChartBar),
            poll_closed(message.poll?, sync, on_jump, cx),
        ),
        MessageKind::Standard
        | MessageKind::Poll
        | MessageKind::Command
        | MessageKind::ThreadEcho
        | MessageKind::Warning => return None,
        // A kind a newer deployment added is drawn as a message, its text the deployment's.
        MessageKind::Unrecognized => return None,
    };
    Some(
        h_flex()
            .flex_row_dir(cx)
            .items_start()
            .gap_2()
            .text_sm()
            .text_color(tokens.ink_muted)
            .child(div().flex_none().mt_0p5().child(icon))
            .child(div().flex_1().min_w_0().child(line))
            .into_any_element(),
    )
}

/// What `message` says as a notice, drawn as [`notice`] draws it, in words alone; `None` for a
/// message drawn as its author's. `community` is the one its people are named by.
pub fn words(
    message: &Message,
    community: Option<CommunityId>,
    store: &RecordStore,
) -> Option<String> {
    let author = || crate::announce::author_of(message, community, store);
    match message.kind {
        MessageKind::Call => {
            let name = store
                .user(message.author)
                .map_or_else(tr::unknown_user, |user| shown_name(user).to_owned());
            Some(call_record(&name, message.call_seconds))
        }
        MessageKind::MissedCall => Some(tr::voice::missed_call(author())),
        MessageKind::MemberJoined => Some(tr::member_joined(author())),
        MessageKind::CommunityGrew => {
            let name = community
                .and_then(|community| store.community(community))
                .map_or_else(tr::community_grew::this_community, |held| held.name.clone());
            Some(growth_text(message.growth.as_ref(), &name))
        }
        MessageKind::PollClosed => {
            let poll = message.poll?;
            Some(match store.poll(poll) {
                Some(poll) => closed_words(poll, store),
                None if store.missing(Missing::Poll(poll)) => tr::poll::unavailable(),
                None => tr::notifications::poll_closed(),
            })
        }
        MessageKind::Standard
        | MessageKind::Poll
        | MessageKind::Command
        | MessageKind::ThreadEcho
        | MessageKind::Warning
        | MessageKind::Unrecognized => None,
    }
}

/// What a closed poll's announcement says: the poll's question, and how it came out.
fn closed_words(poll: &Poll, store: &RecordStore) -> String {
    format!(
        "{} {}",
        tr::poll::closed_notice(&poll.question),
        outcome_text(poll, |writer| store.silenced(writer))
    )
}

/// `user` by the name their profile gives, as a call's record names its starter: a DM's call
/// has no community whose nickname would apply.
fn plain_name(user: UserId, sync: &Sync) -> String {
    let store = sync.store();
    match store.user(user) {
        Some(held) => shown_name(held).to_owned(),
        None => name_in(user, None, sync),
    }
}

/// `key`'s words with the message's author as a chip in its `{name}`.
fn naming(
    key: Key,
    message: &Message,
    community: Option<CommunityId>,
    sync: &Sync,
    cx: &App,
) -> AnyElement {
    let pieces = i18n::parts(key, &[("name", Value::Slot)])
        .into_iter()
        .enumerate()
        .map(|(at, part)| match part {
            Part::Text(text) => said(("notice-words", at), text),
            Part::Slot(_) => {
                let place = Place {
                    community,
                    channel: Some(message.channel_id),
                };
                person_chip(("notice-person", at), message.author, place, sync, cx)
            }
        });
    words_and(pieces, cx)
}

/// `text` of a notice, as a screen reader finds it (`spoken::said`).
fn said(id: impl Into<ElementId>, text: impl Into<SharedString>) -> AnyElement {
    crate::spoken::said(id, text)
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

/// What a closed poll's announcement says: the poll's question, how it came out, and a link
/// to it; the poll is read when not held, and said gone when the deployment no longer has it.
/// The words are made here from the poll's final tally, so they read in the reader's language.
fn poll_closed(poll: PollId, sync: &Sync, on_jump: &OnJump, cx: &App) -> AnyElement {
    let store = sync.store();
    let Some(held) = store.poll(poll) else {
        if store.missing(Missing::Poll(poll)) {
            return div().child(tr::poll::unavailable()).into_any_element();
        }
        sync.ensure_poll(poll);
        return waiting::loading(SharedString::from(format!("poll-closed-loading-{poll}")))
            .child(waiting::skeleton().h(px(14.)).w(relative(0.6)).mt_0p5())
            .into_any_element();
    };
    let said = closed_words(held, &store);
    let (target, on_jump) = (held.message_id, on_jump.clone());
    let link = div()
        .id("show-poll")
        .cursor_pointer()
        .text_color(cx.tokens().accent)
        .underline()
        .test_support()
        .role(Role::Link)
        .aria_label(tr::poll::show_poll())
        .tab_index(0)
        .on_click(move |_, window, cx| on_jump(target, window, cx))
        .child(tr::poll::show_poll());
    words_and(
        [
            div()
                .me(rems(0.25), cx)
                .child(self::said("notice-words", said))
                .into_any_element(),
            link.into_any_element(),
        ],
        cx,
    )
}
