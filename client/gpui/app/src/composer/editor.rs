//! The message editor (`MessageEditor.tsx`): what a sent message's body gives way to while its
//! author rewrites it. It writes in the message box's [`Field`], so it completes tags and emoji,
//! turns newly typed emoticons into emoji under the account's preference (those the message was
//! sent with stay as they were written), counts the text's length as it nears the deployment's
//! limit, and docks the emoji keyboard below the message. It opens holding the message's text with
//! each tag, role, and custom emoji read back as a pick of what it names, so they show by name and
//! are sent again as the references they were.
//!
//! Enter saves and Shift+Enter starts a new line, but on a touch screen Enter starts the line and
//! only Save saves; Escape closes what the field has open, then leaves the message as it was.
//! Saving waits while the text is empty or over the limit; text unchanged closes the editor at
//! once, as the deployment would change nothing.

use super::field::{self, Field, StoreNames, Writes};
use crate::failure::failure_text;
use crate::layout::toned;
use crate::message_text::MessageText;
use crate::theme::ActiveTokens as _;
use aspen_client_core::composer::LengthNote;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::{Edited, Sync};
use aspen_wire::MessageId;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

/// The smiley's size beside the editor's Cancel and Save.
const SMILEY: Pixels = px(26.);

/// The editor has closed: saved, unchanged, or cancelled.
pub struct Done;

pub struct MessageEditor {
    message: MessageId,
    field: Field,
    saving: bool,
    /// Why the last save failed, shown until the next try.
    error: Option<String>,
}

impl EventEmitter<Done> for MessageEditor {}

impl MessageEditor {
    /// An editor of `message`, focused, or `None` while the store lacks it.
    pub fn open(
        sync: Sync,
        message: MessageId,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let (channel, decoded) = {
            let store = sync.store();
            let held = store.message(message)?;
            let channel = store.channel(held.channel_id)?;
            let community = match channel.parent_channel {
                Some(parent) => store.channel(parent).and_then(|parent| parent.community),
                None => channel.community,
            };
            let names = StoreNames {
                store: &store,
                community,
            };
            (held.channel_id, names.decode(&held.content))
        };
        let kept = decoded.text.clone();
        Some(cx.new(|cx| {
            let field = Field::new(sync, channel, None, decoded, &kept, window, cx);
            field.focus(window, cx);
            Self {
                message,
                field,
                saving: false,
                error: None,
            }
        }))
    }

    pub fn holds_focus(&self, window: &Window, cx: &App) -> bool {
        self.field.holds_focus(window, cx)
    }

    /// Saves the text, closing the editor once the deployment has it; text unchanged closes it
    /// at once, and text emptied or over the limit saves nothing, since a message is deleted,
    /// not emptied, and the deployment refuses one too long.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let (content, unchanged) = {
            let store = self.field.sync.store();
            let content = self.field.encoded(&store);
            let unchanged = store
                .message(self.message)
                .is_some_and(|held| held.content == content);
            (content, unchanged)
        };
        if content.is_empty() || matches!(self.field.length_note(&content), LengthNote::Over { .. })
        {
            return;
        }
        if unchanged {
            cx.emit(Done);
            return;
        }
        self.saving = true;
        self.error = None;
        cx.notify();
        let (sync, message) = (self.field.sync.clone(), self.message);
        cx.spawn_in(window, async move |editor, cx| {
            let edited = sync.edit_message(message, content).await;
            let _ = editor.update(cx, |editor, cx| match edited {
                Ok(Edited::Edited(_) | Edited::Held(_)) => cx.emit(Done),
                Err(error) => {
                    editor.saving = false;
                    editor.error =
                        Some(failure_text(&error, editor.field.sync.client().base_url()));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Writes for MessageEditor {
    fn field(&self) -> &Field {
        &self.field
    }

    fn field_mut(&mut self) -> &mut Field {
        &mut self.field
    }

    fn after_edit(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    fn escape(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        cx.emit(Done);
        true
    }
}

impl Render for MessageEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let note = {
            let store = self.field.sync.store();
            self.field.length_note(&self.field.encoded(&store))
        };
        let over = matches!(note, LengthNote::Over { .. });
        let empty = self.field.written().text.trim().is_empty();
        let text = MessageText::current(cx);
        let frame = self.field.frame("message-editor-field", cx);
        let smiley = field::smiley(&self.field, 18., SMILEY, cx.tokens().ink_faint, cx).ghost();
        let tokens = cx.tokens();
        // Neither button takes a ground of its own while it is pointed at.
        let bare = |ink| toned(ink, transparent_black(), transparent_black(), cx);
        let theme = cx.theme();
        v_flex()
            .id("message-editor")
            .w_full()
            .mt_1()
            .gap_1()
            .child(frame.child(
                text.field(Textarea::new(&self.field.input).aria_label(tr::edit_message_label())),
            ))
            .children(self.error.clone().map(|error| {
                div()
                    .id("edit-failed")
                    .role(Role::Alert)
                    .text_sm()
                    .text_color(theme.danger)
                    .child(error)
            }))
            .children(field::length_note(note, cx))
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(tokens.ink_faint)
                    .child(div().flex_1().child(tr::editing_hint()))
                    .child(smiley)
                    .child(
                        Button::new("edit-cancel")
                            .custom(bare(tokens.ink_faint).hover_foreground(tokens.ink.into()))
                            .xsmall()
                            .label(tr::cancel())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Done))),
                    )
                    .child(
                        Button::new("edit-save")
                            .custom(bare(tokens.accent))
                            .xsmall()
                            .font_weight(FontWeight::MEDIUM)
                            .label(tr::save())
                            .disabled(self.saving || over || empty)
                            .on_click(cx.listener(|editor, _, window, cx| editor.save(window, cx))),
                    ),
            )
            .children(self.field.keyboard_panel(window, cx))
    }
}
