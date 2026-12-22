//! What a message is written in: the message box's text and the message editor's, one
//! implementation for both, as the TypeScript client's `Composer` and `MessageEditor` share their
//! hooks (`usePickedText`, `useTagging`, `useEmojiCompletion`, `useEmoticons`, `EmojiKeyboard`).
//!
//! A [`Field`] keeps its text with what was picked in it (`PickedText`): each edit of the input's
//! is carried to the picks by where it fell, and edits the field makes itself (a pick, an
//! emoticon becoming its emoji) are written to `written` first and then to the input, whose
//! change then finds nothing new. Words after `@` and `:` complete to tags and emoji in one list
//! (`completions`), and in the message box a text beginning with `/` to bots' commands and their
//! arguments (`commands`). Typed emoticons become emoji under the account's preference
//! (`emoticons`), but for those the field opened with: a sent message's emoticons stay as they
//! were written when it is edited. The emoji keyboard docks below it (`keyboard`).
//!
//! Whatever holds a field ([`Writes`]) says what follows a change of its text, what Enter does,
//! and what Escape does once the field has nothing of its own to close.

use super::emoji_completion::EmojiCompleting;
use super::emoticons::Emoticons;
use super::keyboard::Keyboard;
use super::tagging::Tagging;
use super::{commands, completions};
use crate::icons::Icon;
use crate::layout::touch_only;
use crate::theme::ActiveTokens as _;
use aspen_client_core::composer::picks::{
    PickNames, PickedText, decode_picked, encode_picked, trim_picked,
};
use aspen_client_core::composer::{LengthNote, message_length};
use aspen_client_core::deployments::Deployments;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::EMOTICON_EMOJI;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_client_markup::reply_preview::encode_custom_emoji;
use aspen_wire::{ChannelId, CommunityId, UserId};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{
    Backspace, Enter, Escape, IndentInline, InputEvent, MoveDown, MoveUp, TextareaState,
};
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::ops::Range;

/// What holds a [`Field`]: the message box, or the message editor.
pub trait Writes: Sized + 'static {
    fn field(&self) -> &Field;
    fn field_mut(&mut self) -> &mut Field;
    /// What follows any change of what is written, beyond the field's own completions: others
    /// told the caller is typing, a draft noted, the view drawn again.
    fn after_edit(&mut self, cx: &mut Context<Self>);
    /// Enter, with no completion open to pick from: send, or save. On a touch screen Enter writes
    /// a new line instead, and only a button does this.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>);
    /// Escape, once the field had nothing open to close; whether it was taken.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool;

    /// Follows a change of what is written: the channel's commands read where a command line
    /// needs them, members searched for the word being typed, then [`Writes::after_edit`].
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.field().load_commands_if_needed();
        self.field_mut().search_members(cx);
        self.after_edit(cx);
    }

    /// Puts `emoji`, as the keyboard names it, where the caret is (`Field::insert_emoji`).
    fn insert_emoji(&mut self, emoji: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.field_mut().insert_emoji(emoji, window, cx);
        self.changed(cx);
    }
}

pub struct Field {
    pub(super) sync: Sync,
    /// Where what is written goes: its community's people, roles, and emoji complete what is
    /// typed, and its permissions say whom it may tag. For a thread not made yet, the channel
    /// it is made in, whose permissions are the thread's.
    pub(super) channel: ChannelId,
    /// In the message box, where a text beginning with `/` is a bot's command, the account's
    /// other deployments, which a command's deployment arguments are picked from; `None` in the
    /// editor, since a sent message cannot become a command.
    pub(super) commands: Option<Deployments<Sync>>,
    pub(super) input: Entity<TextareaState>,
    /// The text and what was picked in it, as last seen or written.
    pub(super) written: PickedText,
    /// Where the caret stands, in bytes.
    pub(super) caret: usize,
    pub(super) emoticons: Emoticons,
    pub(super) tagging: Tagging,
    pub(super) emoji_completing: EmojiCompleting,
    pub(super) commanding: commands::Commanding,
    pub(super) keyboard: Option<Keyboard>,
    /// Whether the input was last told that Enter submits, rather than writing a new line as on a
    /// touch screen, which a tablet stops being when it is given a pointer.
    enter_submits: Cell<bool>,
    _input_events: Subscription,
    _caret: Subscription,
}

impl Field {
    /// A field holding `written`, the caret after it. In the message box (`commands`, the
    /// account's other deployments), a line beginning with `/` is a bot's command. `kept` is the text whose emoticons stay as they
    /// are written: a sent message's, being edited.
    pub fn new<H: Writes>(
        sync: Sync,
        channel: ChannelId,
        commands: Option<Deployments<Sync>>,
        written: PickedText,
        kept: &str,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> Field {
        let text = written.text.clone();
        let enter_submits = !touch_only();
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(enter_submits);
            if !text.is_empty() {
                let end = text.len();
                input.set_value(text, window, cx);
                // The caret starts after the text, as a browser's does when a box's text is set.
                input.set_selected_range(end..end, cx);
            }
            input
        });
        let input_events =
            cx.subscribe_in(
                &input,
                window,
                |host: &mut H, _, event, window, cx| match event {
                    InputEvent::Change => {
                        host.field_mut().typed(window, cx);
                        host.changed(cx);
                    }
                    InputEvent::PressEnter { shift, .. } => {
                        if !shift && !touch_only() {
                            host.submit(window, cx)
                        }
                    }
                    InputEvent::Blur => host.field_mut().emoticons.forget(),
                    InputEvent::Focus => host.field_mut().focused(window, cx),
                },
            );
        // The caret moves with no change of text too; completions follow it.
        let caret_watch = cx.observe(&input, |host: &mut H, input, cx| {
            let caret = input.read(cx).cursor();
            let field = host.field_mut();
            if caret != field.caret {
                field.caret = caret;
                cx.notify();
            }
        });
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            // Read as the input is drawn, which no update of the host is under way in.
            let host = cx.weak_entity();
            let names = move |cx: &App| {
                host.read_with(cx, |host, _| host.field().names())
                    .unwrap_or_default()
            };
            crate::spelling::check_written(&input, names, cx);
        }
        Field {
            sync,
            channel,
            commands,
            input,
            caret: written.text.len(),
            written,
            emoticons: Emoticons::keeping(kept),
            tagging: Tagging::default(),
            emoji_completing: EmojiCompleting::default(),
            commanding: commands::Commanding::default(),
            keyboard: None,
            enter_submits: Cell::new(enter_submits),
            _input_events: input_events,
            _caret: caret_watch,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn holds_focus(&self, window: &Window, cx: &App) -> bool {
        let focus = self.input.read(cx).focus_handle(cx);
        focus.contains_focused(window, cx)
    }

    /// Whether it is the message box, whose emoji keyboard is at the window's foot, rather than the
    /// editor's, partway up the list.
    pub(super) fn at_the_foot(&self) -> bool {
        self.commands.is_some()
    }

    pub fn written(&self) -> &PickedText {
        &self.written
    }

    /// The community whose people, roles, and emoji the field names: the channel's, or for a
    /// thread its parent's; `None` in a DM.
    pub fn community(&self, store: &RecordStore) -> Option<CommunityId> {
        let channel = store.channel(self.channel)?;
        match channel.parent_channel {
            Some(parent) => store.channel(parent)?.community,
            None => channel.community,
        }
    }

    /// Whether the text is a bot's command line, which only the message box writes.
    pub fn command_line(&self) -> bool {
        self.commands.is_some() && self.written.text.starts_with('/')
    }

    /// Where the text holds names rather than words, as byte ranges: what was picked, and a bot
    /// command's name, whose spelling is not checked.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn names(&self) -> Vec<Range<usize>> {
        let command = self.command_line().then(|| {
            let text = &self.written.text;
            0..text.find(char::is_whitespace).unwrap_or(text.len())
        });
        let picks = self.written.picks.iter().map(|pick| pick.start..pick.end);
        command.into_iter().chain(picks).collect()
    }

    /// Whether typed emoticons become emoji: the account's "emoticons to emoji" preference,
    /// outside a command line.
    pub fn converts(&self) -> bool {
        !self.command_line() && self.sync.preferences().account(&EMOTICON_EMOJI)
    }

    /// Takes in the input's edit: the picks carried to the new text, and an emoticon just ended
    /// turned into its emoji, which the input is then made to show.
    fn typed(&mut self, window: &mut Window, cx: &mut App) {
        let (value, caret, composing) = {
            let input = self.input.read(cx);
            (
                input.value().to_string(),
                input.cursor(),
                input.is_composing(),
            )
        };
        self.caret = caret;
        if value == self.written.text {
            return;
        }
        let converting = !composing && self.converts();
        let (written, conversion) = self
            .emoticons
            .typed(&self.written, &value, caret, converting);
        self.written = written;
        if let Some(conversion) = conversion {
            self.caret = conversion.caret;
            let emoji =
                conversion.held.text[conversion.emoji.start..conversion.emoji.end].to_owned();
            self.input.update(cx, |input, cx| {
                input.set_selected_range(conversion.emoticon.start..conversion.emoticon.end, cx);
                input.replace(emoji, window, cx);
                input.set_selected_range(conversion.caret..conversion.caret, cx);
            });
        }
    }

    /// Backspace straight after an emoticon became its emoji puts the emoticon back as it was
    /// typed, deleting nothing; whether it did.
    fn take_back(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let (text, selected) = {
            let input = self.input.read(cx);
            (input.value().to_string(), input.selected_range())
        };
        let Some(conversion) = self.emoticons.take_back(&text, selected) else {
            return false;
        };
        let emoticon =
            conversion.typed.text[conversion.emoticon.start..conversion.emoticon.end].to_owned();
        self.written = conversion.typed.clone();
        self.caret = conversion.typed_caret;
        self.input.update(cx, |input, cx| {
            input.set_selected_range(conversion.emoji.start..conversion.emoji.end, cx);
            input.replace(emoticon, window, cx);
            input.set_selected_range(conversion.typed_caret..conversion.typed_caret, cx);
        });
        true
    }

    /// Makes the field hold `written`, the caret after it, with nothing open or kept from what
    /// it held before.
    pub fn set(&mut self, written: PickedText, window: &mut Window, cx: &mut App) {
        let end = written.text.len();
        self.input.update(cx, |input, cx| {
            input.set_value(written.text.clone(), window, cx);
            input.set_selected_range(end..end, cx);
        });
        self.written = written;
        self.caret = end;
        self.reset();
    }

    /// Empties the field.
    pub fn clear(&mut self, window: &mut Window, cx: &mut App) {
        self.set(PickedText::default(), window, cx);
    }

    /// Forgets where completions were dismissed and the emoticons kept as typed, once the field
    /// holds other text.
    fn reset(&mut self) {
        self.tagging.reset();
        self.emoji_completing.reset();
        self.commanding.reset();
        self.emoticons.clear();
    }

    /// The text as it is sent: trimmed, an emoticon left at its end as its emoji, each pick as
    /// its reference, and a custom emoji's `:name:` typed by hand looked up among the
    /// community's.
    pub fn encoded(&self, store: &RecordStore) -> String {
        let custom: Vec<(String, String)> = self
            .custom_emoji(store)
            .into_iter()
            .map(|emoji| (emoji.name.clone(), emoji.id.0.to_string()))
            .collect();
        encode_picked(
            &trim_picked(&if self.converts() {
                self.emoticons.outgoing(&self.written)
            } else {
                self.written.clone()
            }),
            |text| encode_custom_emoji(text, &custom),
        )
    }

    /// The deployment's limit on a message's characters, once known.
    pub fn max_length(&self) -> Option<usize> {
        self.sync
            .client()
            .known_limits()
            .and_then(|limits| usize::try_from(limits.message_chars).ok())
    }

    /// What the line beneath the field says of `content`'s length, the text as it is sent.
    pub fn length_note(&self, content: &str) -> LengthNote {
        LengthNote::of(message_length(content), self.max_length())
    }

    /// Escape in the field closes the completions first, then puts the emoji keyboard away;
    /// whether it was taken.
    fn escape<H: 'static>(&mut self, window: &mut Window, cx: &mut Context<H>) -> bool {
        self.dismiss_completions(cx) || self.close_keyboard(window, cx)
    }

    /// The frame the field's input is drawn in, named `id`: the list of what the word at the
    /// caret completes to above it, the status saying what that list holds, and the keys the
    /// completions and emoticons take before the input does. Whoever holds the field puts the
    /// input in it.
    pub fn frame<H: Writes>(&self, id: &'static str, cx: &mut Context<H>) -> Stateful<Div> {
        let enter_submits = !touch_only();
        if self.enter_submits.replace(enter_submits) != enter_submits {
            self.input
                .update(cx, |input, cx| input.set_submit_on_enter(enter_submits, cx));
        }
        let offered = {
            let store = self.sync.store();
            self.offered(&store)
        };
        let suggestions = offered
            .as_ref()
            .map(|offered| self.suggestion_list(offered, cx));
        let announcement = offered
            .as_ref()
            .map(completions::Offered::announcement)
            .unwrap_or_default();
        let open = offered.as_ref().is_some_and(|offered| offered.len() > 0);
        div()
            .id(id)
            .relative()
            .capture_action(cx.listener(move |host: &mut H, _: &MoveUp, _, cx| {
                if open {
                    host.field_mut().step_completions(-1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |host: &mut H, _: &MoveDown, _, cx| {
                if open {
                    host.field_mut().step_completions(1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |host: &mut H, _: &Enter, window, cx| {
                if open && host.field_mut().pick_current(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(
                cx.listener(move |host: &mut H, _: &IndentInline, window, cx| {
                    if open && host.field_mut().pick_current(window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(cx.listener(|host: &mut H, _: &Escape, window, cx| {
                if host.field_mut().escape(window, cx) || host.escape(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|host: &mut H, _: &Backspace, window, cx| {
                if host.field_mut().take_back(window, cx) {
                    cx.stop_propagation();
                }
            }))
            // Anything else pressed, or a press in the field, gives up taking the last emoticon
            // back.
            .capture_key_down(cx.listener(|host: &mut H, event: &KeyDownEvent, _, _| {
                if event.keystroke.key != "backspace" {
                    host.field_mut().emoticons.forget();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|host: &mut H, _, _, _| host.field_mut().emoticons.forget()),
            )
            .children(suggestions)
            .child(
                div()
                    .id("completion-status")
                    .role(Role::Status)
                    .absolute()
                    .size_0()
                    .overflow_hidden()
                    .aria_label(announcement)
                    .test_support(),
            )
    }
}

/// Beneath a field: nothing while the text is well within the deployment's limit, or while that
/// is not known; a count of its characters once it nears it, and once over it, how far, while
/// sending or saving waits.
pub fn length_note(note: LengthNote, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let (length, max, over) = match note {
        LengthNote::Quiet => return None,
        LengthNote::Count { length, max } => (length, max, false),
        LengthNote::Over { length, max } => (length, max, true),
    };
    Some(
        h_flex()
            .gap_2()
            .text_xs()
            .text_color(if over {
                theme.danger
            } else {
                theme.muted_foreground
            })
            .when(over, |note| {
                note.child(
                    div()
                        .id("message-too-long")
                        .role(Role::Alert)
                        .flex_1()
                        // Wraps rather than pushing the count out of the row.
                        .min_w_0()
                        .child(tr::message_too_long(max, length - max))
                        .test_support(),
                )
            })
            .child(
                div()
                    .id("message-length")
                    .flex_none()
                    .ml_auto()
                    .child(tr::message_length_count(length, max))
                    .test_support(),
            )
            .into_any_element(),
    )
}

/// The smiley, `side` pixels across in `ink`, that opens the emoji keyboard or puts it away, in a button
/// `size` across; in the accent, its border too, while the keyboard is open.
pub fn smiley<H: Writes>(
    field: &Field,
    side: f32,
    size: Pixels,
    ink: Rgba,
    cx: &mut Context<H>,
) -> Button {
    let open = field.keyboard_open();
    let accent = cx.tokens().accent;
    Button::new("emoji-keyboard-toggle")
        .text_color(if open { accent } else { ink })
        .when(open, |button| button.border_color(accent))
        .size(size)
        .flex_none()
        .icon(Icon::Smiley.sized(side))
        .accessibility_label(tr::emoji::insert())
        .aria_expanded(open)
        .tooltip(tr::emoji::insert())
        .on_click(
            cx.listener(|host: &mut H, _, window, cx| super::keyboard::toggle(host, window, cx)),
        )
}

/// The names a sent message's references are shown by in a field: people and roles as the store
/// knows them, and the community's own emoji, each read back as a pick of what it names.
pub struct StoreNames<'a> {
    pub store: &'a RecordStore,
    pub community: Option<CommunityId>,
}

impl StoreNames<'_> {
    /// `content`, a message as it was sent, as a field holds it.
    pub fn decode(&self, content: &str) -> PickedText {
        decode_picked(content, self)
    }
}

impl PickNames for StoreNames<'_> {
    fn username_of(&self, id: &str) -> Option<String> {
        let id = uuid::Uuid::parse_str(id).ok()?;
        self.store
            .user(UserId::from(id))
            .map(|user| aspen_client_core::identity::username(user).to_owned())
    }

    fn role_name_of(&self, id: &str) -> Option<String> {
        let id = uuid::Uuid::parse_str(id).ok()?;
        self.store.role(id.into()).map(|role| role.name.clone())
    }

    fn emoji_name_of(&self, id: &str) -> Option<String> {
        let id = uuid::Uuid::parse_str(id).ok()?;
        self.community?;
        self.store
            .custom_emoji_by_id(id.into())
            .map(|emoji| emoji.name.clone())
    }
}
