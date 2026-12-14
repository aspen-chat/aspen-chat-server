//! The emoji keyboard (`EmojiKeyboard.tsx`): the emoji picker docked below the box across its
//! width, opened and put away by the smiley left of Send. It stays for as many picks as are made,
//! each written where the box's caret is ([`Composer::insert_emoji`]) with the focus back in the
//! box, until the smiley, or Escape in the box or in the keyboard, puts it away and gives the box
//! the focus. With a pointer it is 45% of the window's height, at most 360 pixels. It is made
//! afresh each time it opens, as the TypeScript client's is, so it opens on every category with
//! no search; the box is per channel, so another channel's has its own, closed.

use super::Composer;
use crate::emoji_picker::{EmojiPicker, Placement};
use crate::foot::CONTROL;
use crate::icons::Icon;
use aspen_client_core::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme, Icon as Glyph, Selectable as _};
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

impl Composer {
    pub(super) fn keyboard_open(&self) -> bool {
        self.keyboard.is_some()
    }

    pub(super) fn toggle_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keyboard.is_some() {
            self.close_keyboard(window, cx);
            return;
        }
        let community = self.community(&self.sync.store());
        let sync = self.sync.clone();
        let (on_pick, on_close) = (self.this.clone(), self.this.clone());
        let picker = cx.new(|cx| {
            EmojiPicker::new(
                sync,
                community,
                Placement::Docked,
                Rc::new(move |picked, window, cx| {
                    let _ = on_pick.update(cx, |composer, cx| {
                        composer.insert_emoji(&picked.reference(), window, cx);
                        composer.focus(window, cx);
                    });
                }),
                Rc::new(move |window, cx| {
                    let _ = on_close.update(cx, |composer, cx| composer.close_keyboard(window, cx));
                }),
                window,
                cx,
            )
        });
        self.keyboard = Some(Keyboard { picker });
        cx.notify();
    }

    /// Puts the keyboard away and the focus back in the box, so writing goes on where it left
    /// off.
    pub(super) fn close_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keyboard.take().is_some() {
            self.focus(window, cx);
            cx.notify();
        }
    }

    /// The smiley left of Send, which opens the keyboard or puts it away, at every width.
    pub(super) fn smiley_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.keyboard_open();
        Button::new("emoji-keyboard-toggle")
            .ghost()
            .size(CONTROL)
            .flex_none()
            .icon(Glyph::new(Icon::Smiley))
            .accessibility_label(tr::emoji::insert())
            .aria_expanded(open)
            .selected(open)
            .tooltip(tr::emoji::insert())
            .on_click(cx.listener(|composer, _, window, cx| composer.toggle_keyboard(window, cx)))
    }

    /// The keyboard docked below the box, while it is open.
    pub(super) fn keyboard_panel(&self, window: &Window, cx: &App) -> Option<AnyElement> {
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
