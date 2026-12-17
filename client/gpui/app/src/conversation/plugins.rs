//! What plugins put on a conversation's messages, as the conversation holds it: the card of each
//! message and the reader's presses of its buttons, the notes plugins keep about each message,
//! and the marks after its text.

use super::Conversation;
use crate::markdown::AfterMark;
use crate::plugins::drawn::{self, OnPress, Pressing};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::store::RecordStore;
use aspen_wire::message_enum::Message;
use aspen_wire::{CommunityId, MessageId};
use gpui_kit::*;
use std::collections::HashMap;
use std::rc::Rc;

/// The reader's presses of cards' buttons, by message: the button on its way, and why the last
/// failed.
#[derive(Default)]
pub(super) struct Presses {
    pressing: HashMap<MessageId, String>,
    failed: HashMap<MessageId, String>,
}

impl Conversation {
    /// What is drawn after `message`'s text: its edited mark and the plugins that changed it.
    pub(super) fn after_marks(&self, message: &Message, store: &RecordStore) -> Vec<AfterMark> {
        let edited = message.edited_at.map(|at| AfterMark::Words {
            text: tr::edited(),
            tip: tr::edited_at(i18n::date_time(self.io.local_time(at.timestamp_millis()))),
        });
        edited
            .into_iter()
            .chain(drawn::altered_by(message, store))
            .collect()
    }

    /// The card `message` carries, its buttons pressing as the reader.
    pub(super) fn plugin_card(
        &self,
        message: &Message,
        store: &RecordStore,
        community: Option<CommunityId>,
        cx: &App,
    ) -> Option<AnyElement> {
        message.card.as_ref()?;
        let id = message.id;
        let this = self.this.clone();
        let on_press: OnPress = Rc::new(move |button, _, cx| {
            let _ = this.update(cx, |conversation, cx| conversation.press(id, button, cx));
        });
        drawn::card(
            message,
            store,
            community,
            &self.io,
            Pressing {
                button: self.card_presses.pressing.get(&id).cloned(),
                failure: self.card_presses.failed.get(&id).cloned(),
                on_press: Some(on_press),
            },
            cx,
        )
    }

    /// Presses `button` of `message`'s card, as the reader. What failed is the plugin's to say,
    /// and it may say anything, so every failure reads the same.
    fn press(&mut self, message: MessageId, button: String, cx: &mut Context<Self>) {
        if self.card_presses.pressing.contains_key(&message) {
            return;
        }
        self.card_presses.pressing.insert(message, button.clone());
        self.card_presses.failed.remove(&message);
        self.remeasure(message);
        let sync = self.sync.clone();
        cx.spawn(async move |conversation, cx| {
            let worked = sync.press_card_button(message, &button).await;
            let _ = conversation.update(cx, |conversation, cx| {
                conversation.card_presses.pressing.remove(&message);
                if !worked {
                    let plugin = {
                        let store = conversation.sync.store();
                        store
                            .message(message)
                            .and_then(|held| held.card.as_ref())
                            .and_then(|card| store.plugin(&card.plugin))
                            .map(|plugin| plugin.name.clone())
                            .unwrap_or_default()
                    };
                    conversation
                        .card_presses
                        .failed
                        .insert(message, tr::plugins::press_failed(plugin));
                }
                conversation.remeasure(message);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
