//! Soft-keyboard text input: `GameTextInput` on one side, GPUI's `InputHandler` on the other.
//!
//! `GameTextInput` keeps an editable copy of the focused field. The IME edits that copy (commit,
//! compose, delete around the cursor, move the selection) and reports the whole new state; this
//! module diffs it against the *mirror*, the state both sides last agreed on, and turns the
//! difference into `replace_text_in_range` / `replace_and_mark_text_in_range` /
//! `unmark_text` / `set_selected_text_range` calls. In the other direction, whenever the field
//! changes by itself (app edits, hardware keys, focus moving to another field) the new state is
//! pushed to the editable, so the IME's view of the text, its suggestions and its backspace stay
//! right.
//!
//! GPUI only tells the platform that text input state changed from inside window updates, where
//! the input handler cannot be called. Those notifications set flags; `flush` runs from the event
//! loop, after the update, and does the work.

use std::{
    cell::{Cell, RefCell},
    ops::Range,
};

use android_activity::{
    AndroidApp,
    input::{ImeOptions, InputType, TextInputAction as ImeAction, TextInputState, TextSpan},
};
use gpui::{
    Autocapitalize, PlatformInputHandler, TextInputAction, TextInputConfiguration,
    TextInputStateChange,
};

use crate::{
    callback_slot::CallbackSlot,
    ime_diff::{self, ImeState, Plan},
};

/// How much text around the selection is mirrored when the field reports neither its length nor
/// an editable range.
const FALLBACK_CONTEXT: usize = 256;

// `android.text.InputType` bits.
const TYPE_CLASS_TEXT: u32 = 0x1;
const TYPE_TEXT_FLAG_CAP_CHARACTERS: u32 = 0x1000;
const TYPE_TEXT_FLAG_CAP_WORDS: u32 = 0x2000;
const TYPE_TEXT_FLAG_CAP_SENTENCES: u32 = 0x4000;
const TYPE_TEXT_FLAG_AUTO_CORRECT: u32 = 0x8000;
const TYPE_TEXT_FLAG_MULTI_LINE: u32 = 0x2_0000;
const TYPE_TEXT_FLAG_NO_SUGGESTIONS: u32 = 0x8_0000;

/// The state both sides last agreed on, and where it starts in the handler's document (the
/// mirror may be a window of a long document; the IME's offsets are relative to it).
#[derive(Clone)]
struct Mirror {
    base: usize,
    state: ImeState,
}

pub(crate) struct ImeBridge {
    app: AndroidApp,
    mirror: RefCell<Option<Mirror>>,
    /// A focus change not yet applied: `Some(true)` gained, `Some(false)` lost.
    focus: Cell<Option<bool>>,
    focused: Cell<bool>,
    /// The field changed since the last push.
    dirty: Cell<bool>,
    configuration: RefCell<TextInputConfiguration>,
    configuration_dirty: Cell<bool>,
}

impl ImeBridge {
    pub(crate) fn new(app: AndroidApp) -> Self {
        Self {
            app,
            mirror: RefCell::new(None),
            focus: Cell::new(None),
            focused: Cell::new(false),
            dirty: Cell::new(false),
            configuration: RefCell::new(TextInputConfiguration::default()),
            configuration_dirty: Cell::new(false),
        }
    }

    /// GPUI's notification, called inside a window update: only records it.
    pub(crate) fn state_changed(&self, change: TextInputStateChange) {
        match change {
            TextInputStateChange::FocusGained => self.focus.set(Some(true)),
            TextInputStateChange::FocusLost => self.focus.set(Some(false)),
            TextInputStateChange::SelectionChanged | TextInputStateChange::ContentChanged => {
                self.dirty.set(true)
            }
        }
    }

    pub(crate) fn set_configuration(&self, configuration: TextInputConfiguration) {
        *self.configuration.borrow_mut() = configuration;
        self.configuration_dirty.set(true);
    }

    /// Applies what the notifications recorded. Call from the event loop, outside window updates.
    pub(crate) fn flush(&self, handler: &CallbackSlot<PlatformInputHandler>) {
        match self.focus.take() {
            Some(true) => {
                self.focused.set(true);
                self.configuration_dirty.set(true);
                self.dirty.set(true);
                // Another field may be focused now: its text is not the mirror.
                self.mirror.borrow_mut().take();
                self.apply_configuration();
                self.app.show_soft_input(true);
            }
            Some(false) => {
                self.focused.set(false);
                self.dirty.set(false);
                self.mirror.borrow_mut().take();
                self.app.hide_soft_input(false);
            }
            None => {}
        }
        if !self.focused.get() {
            return;
        }
        if self.configuration_dirty.get() {
            self.apply_configuration();
        }
        if self.dirty.replace(false) {
            self.push(handler);
        }
    }

    fn apply_configuration(&self) {
        self.configuration_dirty.set(false);
        let (input_type, action, options) = editor_info(&self.configuration.borrow());
        self.app.set_ime_editor_info(input_type, action, options);
    }

    /// Sends the field's state to the IME unless it already has it.
    fn push(&self, handler: &CallbackSlot<PlatformInputHandler>) {
        let Some(current) = handler.with(snapshot).flatten() else {
            return;
        };
        if self
            .mirror
            .borrow()
            .as_ref()
            .is_some_and(|mirror| mirror.base == current.base && mirror.state == current.state)
        {
            return;
        }
        self.app.set_text_input_state(to_ime(&current.state));
        *self.mirror.borrow_mut() = Some(current);
    }

    /// The IME changed its editable: replay the change on the field.
    pub(crate) fn handle_text_event(
        &self,
        handler: &CallbackSlot<PlatformInputHandler>,
        event: &TextInputState,
    ) {
        if !self.focused.get() {
            return;
        }
        let Some(mirror) = self.mirror.borrow().clone() else {
            // The IME spoke before it was given the field's text; give it, drop the event.
            self.dirty.set(true);
            return;
        };
        let new = from_ime(event);
        if new == mirror.state {
            return;
        }
        let plan = ime_diff::plan(&mirror.state, &new);
        handler.with(|handler| apply(handler, mirror.base, &plan));
        *self.mirror.borrow_mut() = Some(Mirror {
            base: mirror.base,
            state: new,
        });
        // The field may have refused or changed part of the edit; the next flush compares.
        self.dirty.set(true);
    }
}

fn apply(handler: &mut PlatformInputHandler, base: usize, plan: &Plan) {
    let shift = |range: &Range<usize>| range.start + base..range.end + base;
    if let Some(edit) = &plan.edit {
        handler.replace_text_in_range(Some(shift(&edit.range)), &edit.text);
    }
    if let Some(mark) = &plan.mark {
        handler.replace_and_mark_text_in_range(
            Some(shift(&mark.range)),
            &mark.text,
            mark.selection.clone(),
        );
    } else if plan.unmark {
        handler.unmark_text();
    }
    let wanted = shift(&plan.selection);
    let current = handler
        .selected_text_range(true)
        .map(|selection| selection.range);
    if current.as_ref() != Some(&wanted) {
        handler.set_selected_text_range(wanted);
    }
}

/// The field's state, as the part of the document the IME mirrors.
fn snapshot(handler: &mut PlatformInputHandler) -> Option<Mirror> {
    let selection = handler.selected_text_range(true)?;
    let window = handler
        .text_input_editable_range()
        .or_else(|| handler.text_length_utf16().map(|length| 0..length))
        .unwrap_or_else(|| {
            selection.range.start.saturating_sub(FALLBACK_CONTEXT)
                ..selection.range.end + FALLBACK_CONTEXT
        });
    let mut adjusted = None;
    let text = handler.text_for_range(window.clone(), &mut adjusted)?;
    let window = adjusted.unwrap_or(window);
    let base = window.start;
    let relative =
        |range: Range<usize>| range.start.saturating_sub(base)..range.end.saturating_sub(base);
    let state = ImeState {
        text,
        selection: relative(selection.range),
        reversed: selection.reversed,
        compose: handler.marked_text_range().map(relative),
    }
    .normalized();
    Some(Mirror { base, state })
}

/// `GameTextInput`'s offsets are Java string indices: UTF-16 code units, even though the text
/// reaches Rust as UTF-8.
fn from_ime(event: &TextInputState) -> ImeState {
    let span = |span: &TextSpan| span.start.min(span.end)..span.start.max(span.end);
    ImeState {
        text: event.text.clone(),
        selection: span(&event.selection),
        reversed: event.selection.start > event.selection.end,
        compose: event.compose_region.as_ref().map(span),
    }
    .normalized()
}

fn to_ime(state: &ImeState) -> TextInputState {
    let (start, end) = if state.reversed {
        (state.selection.end, state.selection.start)
    } else {
        (state.selection.start, state.selection.end)
    };
    TextInputState {
        text: state.text.clone(),
        selection: TextSpan { start, end },
        compose_region: state.compose.as_ref().map(|range| TextSpan {
            start: range.start,
            end: range.end,
        }),
    }
}

/// Keyboard type and enter-key presentation for a field's preferences. A field whose enter key
/// inserts a line break is multi-line; anything else is a single line.
fn editor_info(configuration: &TextInputConfiguration) -> (InputType, ImeAction, ImeOptions) {
    let mut bits = TYPE_CLASS_TEXT;
    if configuration.autocorrect {
        bits |= TYPE_TEXT_FLAG_AUTO_CORRECT;
    }
    bits |= match configuration.autocapitalize {
        Autocapitalize::None => 0,
        Autocapitalize::Words => TYPE_TEXT_FLAG_CAP_WORDS,
        Autocapitalize::Sentences => TYPE_TEXT_FLAG_CAP_SENTENCES,
        Autocapitalize::Characters => TYPE_TEXT_FLAG_CAP_CHARACTERS,
    };
    if !configuration.suggestions {
        bits |= TYPE_TEXT_FLAG_NO_SUGGESTIONS;
    }
    let action = match configuration.input_action {
        TextInputAction::Unspecified => ImeAction::Unspecified,
        TextInputAction::Enter => {
            bits |= TYPE_TEXT_FLAG_MULTI_LINE;
            ImeAction::None
        }
        TextInputAction::Done => ImeAction::Done,
        TextInputAction::Go => ImeAction::Go,
        TextInputAction::Next => ImeAction::Next,
        TextInputAction::Previous => ImeAction::Previous,
        TextInputAction::Search => ImeAction::Search,
        TextInputAction::Send => ImeAction::Send,
    };
    let mut options = ImeOptions::IME_FLAG_NO_FULLSCREEN;
    options.set_action(action);
    (InputType::from_bits_retain(bits), action, options)
}
