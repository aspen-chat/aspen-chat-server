//! The emoji keyboard (`EmojiKeyboard.tsx`): the emoji picker docked below a field across its
//! width, below the message box, or below the message the editor rewrites, opened and put away by
//! the field's smiley (`field::smiley`). It stays for as many picks as are made, each written
//! where the field's caret is ([`Writes::insert_emoji`]) with the focus back in the field, until
//! the smiley, or Escape in the field or in the keyboard, puts it away and gives the field the
//! focus. With a pointer it is 45% of the window's height, at most 360 pixels. It is made afresh
//! each time it opens, as the TypeScript client's is, so it opens on every category with no
//! search; the box is per channel, so another channel's has its own, closed.

use super::field::{Field, Writes};
use crate::emoji_picker::{EmojiPicker, Placement};
use aspen_client_core::i18n::tr;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use std::rc::Rc;

/// The most of the window's height the keyboard takes with a pointer (`POINTER_SHARE`).
const POINTER_SHARE: f32 = 0.45;
/// The tallest it is with a pointer (`POINTER_MAX_PX`).
const POINTER_MAX: Pixels = px(360.);

/// The keyboard while it is open.
pub struct Keyboard {
    picker: Entity<EmojiPicker>,
}

/// Opens `host`'s keyboard, or puts it away.
pub(super) fn toggle<H: Writes>(host: &mut H, window: &mut Window, cx: &mut Context<H>) {
    let field = host.field_mut();
    if field.keyboard.is_some() {
        field.close_keyboard(window, cx);
        return;
    }
    let community = field.community(&field.sync.store());
    let sync = field.sync.clone();
    let this = cx.entity().downgrade();
    let (on_pick, on_close) = (this.clone(), this);
    let picker = cx.new(|cx| {
        EmojiPicker::new(
            sync,
            community,
            Placement::Docked,
            Rc::new(move |picked, window, cx| {
                let _ = on_pick.update(cx, |host: &mut H, cx| {
                    host.insert_emoji(&picked.reference(), window, cx);
                    host.field().focus(window, cx);
                });
            }),
            Rc::new(move |window, cx| {
                let _ = on_close.update(cx, |host: &mut H, cx| {
                    host.field_mut().close_keyboard(window, cx);
                });
            }),
            window,
            cx,
        )
    });
    host.field_mut().keyboard = Some(Keyboard { picker });
    cx.notify();
}

impl Field {
    pub(super) fn keyboard_open(&self) -> bool {
        self.keyboard.is_some()
    }

    /// Puts the keyboard away and the focus back in the field, so writing goes on where it left
    /// off; whether it was open.
    pub(super) fn close_keyboard<H: 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> bool {
        if self.keyboard.take().is_none() {
            return false;
        }
        self.focus(window, cx);
        cx.notify();
        true
    }

    /// The keyboard docked below the field, while it is open.
    pub fn keyboard_panel(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let keyboard = self.keyboard.as_ref()?;
        let height = (window.viewport_size().height * POINTER_SHARE).min(POINTER_MAX);
        Some(
            div()
                .id("emoji-keyboard")
                .role(Role::Group)
                .aria_label(tr::emoji::keyboard())
                .h(height)
                .flex_none()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(keyboard.picker.clone())
                .test_support()
                .into_any_element(),
        )
    }
}
