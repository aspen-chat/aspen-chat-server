//! The emoji keyboard (`EmojiKeyboard.tsx`): the emoji picker docked below a field across its
//! width, below the message box, or below the message the editor rewrites, opened and put away by
//! the field's smiley (`field::smiley`). It stays for as many picks as are made, each written
//! where the field's caret is ([`Writes::insert_emoji`]) with the focus back in the field, until
//! the smiley, or Escape in the field or in the keyboard, puts it away and gives the field the
//! focus. On a touch screen it takes the place of the device's own (`soft_keyboard`): the field
//! lets the focus go as it opens and is not given it back by a pick, and touching the field puts it
//! away, as the platform's back gesture does with no keyboard in its place. It is made afresh each
//! time it opens, as the TypeScript client's is, so it opens on every category with no search; the
//! box is per channel, so another channel's has its own, closed.

use super::field::{Field, Writes};
use crate::emoji_picker::{EmojiPicker, Placement};
use crate::layout::touch_only;
use crate::soft_keyboard::{self, Stand};
use aspen_client_core::i18n::tr;
use gpui_kit::base::claims_back;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use std::rc::Rc;

/// The keyboard as last opened, and its place, which says whether it is open still.
pub struct Keyboard {
    picker: Entity<EmojiPicker>,
    stand: Rc<Stand>,
}

/// Opens `host`'s keyboard, or puts it away.
pub(super) fn toggle<H: Writes>(host: &mut H, window: &mut Window, cx: &mut Context<H>) {
    let field = host.field_mut();
    if field.keyboard_open() {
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
                    if !touch_only() {
                        host.field().focus(window, cx);
                    }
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
    let docked = touch_only() && host.field().at_the_foot();
    let stand = Stand::open(docked, cx);
    host.field_mut().keyboard = Some(Keyboard { picker, stand });
    if touch_only() {
        window.blur(cx);
    }
    cx.notify();
}

impl Field {
    pub(super) fn keyboard_open(&self) -> bool {
        self.keyboard
            .as_ref()
            .is_some_and(|keyboard| keyboard.stand.is_open())
    }

    /// The field has taken the focus: on a touch screen the device's keyboard rises for it, in the
    /// emoji keyboard's place.
    pub(super) fn focused<H: 'static>(&mut self, window: &mut Window, cx: &mut Context<H>) {
        if touch_only() {
            self.put_keyboard_away(window, cx);
        }
    }

    fn put_keyboard_away<H: 'static>(&mut self, window: &mut Window, cx: &mut Context<H>) -> bool {
        let Some(keyboard) = self.keyboard.as_ref().filter(|_| self.keyboard_open()) else {
            return false;
        };
        keyboard.stand.put_away(window, cx);
        cx.notify();
        true
    }

    /// Puts the keyboard away and the focus back in the field, so writing goes on where it left
    /// off; whether it was open.
    pub(super) fn close_keyboard<H: 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> bool {
        if !self.put_keyboard_away(window, cx) {
            return false;
        }
        self.focus(window, cx);
        if touch_only() {
            // Asked for within the press, outside which a phone's browser raises no keyboard.
            window.request_virtual_keyboard();
        }
        true
    }

    /// The keyboard docked below the field while it is open, or the room it keeps for the device's
    /// own to rise in its place.
    pub fn keyboard_panel(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let keyboard = self.keyboard.as_ref()?;
        let height = keyboard.stand.room(window, cx)?;
        if !keyboard.stand.is_open() {
            return Some(
                div()
                    .h(height)
                    .flex_none()
                    .bg(cx.theme().popover)
                    .into_any_element(),
            );
        }
        // At the window's foot its ground runs on beneath what the system draws there, with the
        // emoji above that; elsewhere that has been left out already, so the two are as tall.
        let drawn_over = window.insets().safe_area.bottom;
        let (height, beneath) = if keyboard.stand.is_docked() {
            (height, drawn_over)
        } else {
            (height - drawn_over, px(0.))
        };
        Some(
            div()
                .id("emoji-keyboard")
                .role(Role::Group)
                .aria_label(tr::emoji::keyboard())
                .h(height)
                .pb(beneath)
                .flex_none()
                .bg(cx.theme().popover)
                .border_t_1()
                .border_color(cx.theme().border)
                .child(claims_back(soft_keyboard::dismiss))
                .child(keyboard.picker.clone())
                .test_support()
                .into_any_element(),
        )
    }
}
