//! Text for assistive technology to read out politely, from anywhere (`announce.ts`):
//! [`announce`] adds it to the one live region [`announcer`] draws at the root of each window.
//! Each announcement is a node of its own, the last few kept, since screen readers read what is
//! added to a region more reliably than what changes in it (`Announcer.tsx`). [`Arrivals`] reads
//! out the messages arriving in the conversation on screen, where the reader asked
//! (`announcing-arrivals.md`).

use crate::spoken::said;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::media::is_image_type;
use aspen_client_core::notices::growth_text;
use aspen_client_core::polls::outcome_text;
use aspen_client_core::preferences::ANNOUNCE_MESSAGES;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::{CommunityId, MessageId};
use gpui_kit::*;
use std::collections::{HashSet, VecDeque};

/// How many announcements the region holds; older ones are long since read.
const KEPT: usize = 5;

/// How recently a message must have arrived, in milliseconds, to be read out, so a conversation
/// opened later is quiet.
const FRESH_MS: i64 = 10_000;

/// What the live region holds, the newest last, each with the number it was announced as.
#[derive(Default)]
struct Announcements {
    held: VecDeque<(usize, SharedString)>,
    next: usize,
}

impl Global for Announcements {}

/// Reads `text` out politely, through every window's live region.
pub fn announce(text: impl Into<SharedString>, cx: &mut App) {
    let announcements = cx.default_global::<Announcements>();
    announcements
        .held
        .push_back((announcements.next, text.into()));
    announcements.next += 1;
    while announcements.held.len() > KEPT {
        announcements.held.pop_front();
    }
    cx.refresh_windows();
}

/// The live region announcements are read from, drawn once at the root of a window. It is drawn
/// as nothing, as the web client's is `sr-only`.
pub fn announcer(cx: &App) -> Stateful<Div> {
    let held = cx
        .try_global::<Announcements>()
        .map(|announcements| announcements.held.clone())
        .unwrap_or_default();
    div()
        .id("announcer")
        .role(Role::Group)
        .a11y_synthetic_children(|region| region.parent_node().set_live(accesskit::Live::Polite))
        .absolute()
        .size_0()
        .invisible()
        .children(
            held.into_iter()
                .map(|(at, text)| said(("announcement", at), text)),
        )
}

/// Which messages of a conversation have been considered for reading out, so each is read once.
#[derive(Default)]
pub struct Arrivals {
    heard: HashSet<MessageId>,
}

impl Arrivals {
    /// Reads out each message of `ids`, the conversation's on screen, that arrived lately, where
    /// the reader asked for it (`ANNOUNCE_MESSAGES`): who wrote it and what it says. The reader's
    /// own messages, those of people they blocked, and history read in (which never arrived)
    /// are left unsaid.
    pub fn hear(
        &mut self,
        ids: &[MessageId],
        community: Option<CommunityId>,
        sync: &Sync,
        cx: &mut App,
    ) {
        self.heard.retain(|id| ids.contains(id));
        if !sync.preferences().device(&ANNOUNCE_MESSAGES) {
            return;
        }
        let said: Vec<String> = {
            let store = sync.store();
            let me = store.me().map(|me| me.id);
            ids.iter()
                .filter(|id| store.arrived_within(**id, FRESH_MS) && self.heard.insert(**id))
                .filter_map(|id| store.message(*id))
                .filter(|message| Some(message.author) != me && !store.blocked(message.author))
                .map(|message| {
                    let (name, body) = described(message, community, &store);
                    tr::notifications::announced(name, body)
                })
                .collect()
        };
        for text in said {
            announce(text, cx);
        }
    }
}

/// What a notification of `message` says (`describe.ts`): who wrote it, and where, as its title,
/// and as its body what [`described`] says it says.
pub(crate) fn notification(message: &Message, store: &RecordStore) -> (String, String) {
    let held = store.channel(message.channel_id);
    let place = match held.and_then(|held| held.parent_channel) {
        Some(parent) => store.channel(parent),
        None => held,
    };
    let community = place.and_then(|place| place.community);
    let (name, body) = described(message, community, store);
    let title = match (
        place,
        community.and_then(|community| store.community(community)),
    ) {
        (Some(place), Some(held)) => {
            tr::notifications::title_in_channel(&name, &place.name, &held.name)
        }
        _ => name,
    };
    (title, body)
}

/// Who wrote `message`, as they go by in `community`, and what it says: its text with spoilers
/// hidden and tags and emoji as names, or for a message with no text of its own what it records,
/// as a notification words it (`describe.ts`).
fn described(
    message: &Message,
    community: Option<CommunityId>,
    store: &RecordStore,
) -> (String, String) {
    let name = author_of(message, community, store);
    let body = said_by(message, &name, community, store);
    (name, body)
}

/// Who wrote `message`, as they go by in `community`.
pub(crate) fn author_of(
    message: &Message,
    community: Option<CommunityId>,
    store: &RecordStore,
) -> String {
    match store.user(message.author) {
        Some(user) => community
            .and_then(|community| store.nickname(community, user.id))
            .unwrap_or_else(|| shown_name(user))
            .to_owned(),
        None => tr::unknown_user(),
    }
}

/// What `message`, written by `name`, says ([`described`]).
pub(crate) fn said_by(
    message: &Message,
    name: &str,
    community: Option<CommunityId>,
    store: &RecordStore,
) -> String {
    let text = crate::composer::line_of(&message.content, store, community);
    if text.trim().is_empty() {
        recorded(message, name, community, store)
    } else {
        text
    }
}

/// What a message with no text of its own says, by its kind.
fn recorded(
    message: &Message,
    name: &str,
    community: Option<CommunityId>,
    store: &RecordStore,
) -> String {
    match message.kind {
        MessageKind::Poll => tr::notifications::poll(),
        MessageKind::PollClosed => match message.poll.and_then(|poll| store.poll(poll)) {
            Some(poll) => format!(
                "{} {}",
                tr::poll::closed_notice(&poll.question),
                outcome_text(poll)
            ),
            None => tr::notifications::poll_closed(),
        },
        MessageKind::MemberJoined => tr::member_joined(name),
        MessageKind::CommunityGrew => {
            let community = community
                .and_then(|community| store.community(community))
                .map(|held| held.name.clone())
                .unwrap_or_else(tr::community_grew::this_community);
            growth_text(message.growth.as_ref(), &community)
        }
        MessageKind::Standard
        | MessageKind::ThreadEcho
        | MessageKind::Call
        | MessageKind::MissedCall
        | MessageKind::Command
        | MessageKind::Warning
        | MessageKind::Unrecognized => held(message, store),
    }
}

/// What a message says by its files alone: pictures when every one is known to be, as the
/// deployment's notification text says of the same message.
fn held(message: &Message, store: &RecordStore) -> String {
    if message.attachments.is_empty() {
        return tr::notifications::new_message();
    }
    let pictures = message.attachments.iter().all(|id| {
        store
            .attachment(*id)
            .is_some_and(|attachment| is_image_type(&attachment.mime_type))
    });
    if pictures {
        tr::notifications::pictures(message.attachments.len() as u64)
    } else {
        tr::notifications::attachment()
    }
}

#[cfg(test)]
mod tests {
    use super::{Message, RecordStore, notification, tr};
    use std::rc::Rc;

    /// A message saying `content`, written over the store's template message.
    fn message(content: &str) -> Message {
        let templates: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../spec/store_templates.json"
        )))
        .unwrap();
        let mut message = templates["message"].clone();
        message["content"] = content.into();
        serde_json::from_value(message).unwrap()
    }

    #[test]
    fn a_notification_hides_what_a_spoiler_hides() {
        let store = RecordStore::new(Rc::new(|| 0));
        let (_, body) = notification(&message("the ending: ||they win|| at last"), &store);
        assert_eq!(
            body,
            format!("the ending: {} at last", tr::replies::spoiler())
        );
    }
}
