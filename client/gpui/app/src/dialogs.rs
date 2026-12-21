//! Opening a dialog, with what Enter does in it decided. A single-line field lets Enter through
//! to the dialog it is in, whose `Confirm` closes it unless the dialog says otherwise, so a dialog
//! opened as gpui-kit opens it would close on Enter in its first field and lose what was typed.
//! Every dialog opens through [`open`], which takes an [`Enter`] (`app/clippy.toml` refuses
//! `open_dialog` and `Dialog::on_ok` elsewhere), so each dialog's answer is written where it opens.
//!
//! The answers follow the TypeScript client: a modal whose fields are a form (`onSubmit`) does
//! what its main button does on Enter, and one that is no form does nothing on Enter. Neither
//! closes on Enter: a form closes itself once what it sent is done, and an alert's OK, which is
//! its main button, is the alert's own (`open_alert_dialog`).

use crate::layout::touch_only;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dialog::{Dialog, DialogId};
use gpui_kit::*;
use std::rc::Rc;

/// What a dialog's Enter does.
pub type Submit = Rc<dyn Fn(&mut Window, &mut App)>;

/// What Enter does in a dialog when nothing inside takes it: a button and a field of several
/// lines take it themselves.
#[derive(Clone)]
pub enum Enter {
    /// Does what the dialog's main button does, as a form's submit does.
    Submits(Submit),
    /// Each field acts on Enter itself (its `InputEvent::PressEnter`), submitting the form it
    /// belongs to; the dialog does nothing more.
    InFields,
    /// Nothing: the dialog is no form, so Enter stands for none of its actions.
    Nothing,
}

impl Enter {
    /// Enter calls `submit` on `form`, the view whose main button it stands for.
    pub fn submits<V: 'static>(
        form: &Entity<V>,
        submit: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Enter {
        let form = form.downgrade();
        Enter::Submits(Rc::new(move |window, cx| {
            let _ = form.update(cx, |form, cx| submit(form, window, cx));
        }))
    }
}

/// Opens a dialog that `build` titles, sizes, and fills, as `open_dialog`'s builder does, where
/// Enter does what `enter` says and never closes it. One that fails to draw closes alone, and a
/// toast says so (`contained::tell_of_layers`).
#[cfg_attr(debug_assertions, track_caller)]
pub fn open(
    window: &mut Window,
    cx: &mut App,
    enter: Enter,
    build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
) -> DialogId {
    #[cfg(debug_assertions)]
    let opener = std::panic::Location::caller().file();
    #[expect(
        clippy::disallowed_methods,
        reason = "the one opening of a dialog, which decides its Enter"
    )]
    window.open_dialog(cx, move |dialog, window, cx| {
        let enter = enter.clone();
        let dialog = build(dialog, window, cx);
        #[cfg(debug_assertions)]
        let dialog = crate::contained::breaking::broken_dialog(opener, dialog);
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place a dialog's Confirm is answered, by its Enter"
        )]
        dialog.on_ok(move |_, window, cx| {
            match &enter {
                Enter::Submits(submit) => submit(window, cx),
                Enter::InFields | Enter::Nothing => {}
            }
            false
        })
    })
}

/// A dialog that holds enough to fill a phone's screen anyway (`touchFullScreenClass`): Settings,
/// or a list of results. On a touch-only screen it takes the whole of it, edge to edge but for what
/// the system draws over the edges; elsewhere it is the dialog it is.
pub trait LargeDialog {
    fn large(self) -> Self;

    /// [`LargeDialog::large`], around what scrolls within itself rather than by the dialog's own
    /// body, as what a settings search moves to must: each part of `content` down to its scroller
    /// takes what height it is given ([`InLargeDialog`]).
    fn large_around(self, content: impl Fn() -> AnyElement + 'static) -> Self;
}

impl LargeDialog for Dialog {
    fn large(self) -> Self {
        if touch_only() { self.fills() } else { self }
    }

    fn large_around(self, content: impl Fn() -> AnyElement + 'static) -> Self {
        if touch_only() {
            self.fills()
                .content(move |room, _, _| room.min_h_0().child(content()))
        } else {
            self.child(content())
        }
    }
}

/// The parts of what a dialog is [`LargeDialog::large_around`].
pub trait InLargeDialog: Styled + Sized {
    /// What holds the scroller among other things, a column.
    fn fills_large(self) -> Self {
        if touch_only() {
            self.flex_1().min_h_0()
        } else {
            self
        }
    }

    /// The scroller: the rest of a screen the dialog fills, and as tall as its contents up to
    /// `at_most` in any other.
    fn scrolls_in_large(self, at_most: impl Into<Length> + Clone) -> Self {
        if touch_only() {
            self.fills_large()
        } else {
            self.max_h(at_most)
        }
    }
}

impl<E: Styled> InLargeDialog for E {}

#[cfg(test)]
mod tests {
    use super::{Enter, InLargeDialog as _, LargeDialog as _, open};
    use crate::layout::testing::TouchOnly;
    use gpui_kit::component::button::Button;
    use gpui_kit::component::menu::{
        ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem,
    };
    use gpui_kit::component::{Root, WindowExt as _, v_flex};
    use gpui_kit::test::{TestSupportExt as _, TestWindowExt as _};
    use gpui_kit::{
        AppContext as _, Bounds, Context, Empty, FocusHandle, InteractiveElement as _, IntoElement,
        ParentElement as _, Pixels, Point, Render, Size, StatefulInteractiveElement as _,
        Styled as _, TestAppContext, VisualTestContext, Window, div, px, size,
    };

    const PHONE: Size<Pixels> = size(px(400.), px(800.));

    struct Beneath;

    impl Render for Beneath {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Empty
        }
    }

    /// A phone's window.
    fn phone(cx: &mut TestAppContext) -> &mut VisualTestContext {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let beneath = cx.new(|_| Beneath);
            Root::new(beneath, window, cx)
        });
        cx.simulate_resize(PHONE);
        cx
    }

    /// Where the open dialog is, and what the element of id `inner` in it is.
    fn drawn(inner: &'static str, cx: &mut VisualTestContext) -> (Bounds<Pixels>, Bounds<Pixels>) {
        cx.run_until_parked();
        for _ in 0..2 {
            cx.update(|window, cx| window.render_frame(cx));
        }
        let inner = cx.update(|window, _| window.find(inner).bounds());
        (cx.debug_bounds("dialog-0").expect("an open dialog"), inner)
    }

    #[gpui_kit::test]
    fn a_large_dialog_fills_a_touch_screen_alone(cx: &mut TestAppContext) {
        let cx = phone(cx);
        for (large, touch) in [(true, true), (true, false), (false, true)] {
            let _touch = touch.then(TouchOnly::new);
            cx.update(|window, cx| {
                open(window, cx, Enter::Nothing, move |dialog, _, _| {
                    let dialog = if large { dialog.large() } else { dialog };
                    dialog
                        .title("A dialog")
                        .child(div().id("inner").size_4().test_support())
                })
            });
            let (dialog, inner) = drawn("inner", cx);
            if large && touch {
                assert_eq!(dialog, Bounds::new(Point::default(), PHONE));
            } else {
                assert!(dialog.left() > px(0.) && dialog.right() < PHONE.width);
                assert!(dialog.size.height < px(200.));
            }
            assert!(dialog.contains(&inner.center()));
            cx.update(|window, cx| window.close_dialog(cx));
            cx.run_until_parked();
        }
    }

    /// What scrolls within itself has the rest of the screen, and its last line can be reached.
    #[gpui_kit::test]
    fn what_a_large_dialog_is_around_takes_the_rest_of_the_screen(cx: &mut TestAppContext) {
        let cx = phone(cx);
        for (touch, rows) in [(true, 2), (true, 40), (false, 40)] {
            let _touch = touch.then(TouchOnly::new);
            cx.update(|window, cx| {
                open(window, cx, Enter::Nothing, move |dialog, _, _| {
                    dialog.title("A dialog").large_around(move || {
                        v_flex()
                            .fills_large()
                            .child(div().flex_none().h(px(40.)).w_full())
                            .child(
                                v_flex()
                                    .id("scroller")
                                    .scrolls_in_large(px(300.))
                                    .overflow_y_scroll()
                                    .children((0..rows).map(|_| div().flex_none().h(px(50.))))
                                    .test_support(),
                            )
                            .into_any_element()
                    })
                })
            });
            let (dialog, scroller) = drawn("scroller", cx);
            if touch {
                let margin = dialog.bottom() - scroller.bottom();
                assert!(margin >= px(0.) && margin < px(40.), "{margin} are left");
                assert!(scroller.size.height > px(500.));
            } else {
                assert_eq!(scroller.size.height, px(300.));
            }
            cx.update(|window, cx| window.close_dialog(cx));
            cx.run_until_parked();
        }
    }

    /// A button with a menu, whose one item opens a dialog, and a context menu with the same.
    struct Menus(FocusHandle);

    impl Render for Menus {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let asks = |menu: PopupMenu| {
                menu.item(PopupMenuItem::new("Ask").on_click(|_, window, cx| {
                    open(window, cx, Enter::Nothing, |dialog, _, _| {
                        dialog.title("A question")
                    });
                }))
            };
            v_flex()
                .child(
                    Button::new("more")
                        .label("More")
                        .dropdown_menu(move |menu, _, _| asks(menu)),
                )
                .child(
                    div()
                        .id("row")
                        .track_focus(&self.0)
                        .size_4()
                        .context_menu(move |menu, _, _| asks(menu)),
                )
        }
    }

    #[gpui_kit::test]
    fn a_dialog_opened_from_a_menu_gives_focus_back_to_what_had_it_before_the_menu(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let row = cx.update(|cx| cx.focus_handle());
        let (_, cx) = cx.add_window_view(|window, cx| {
            let menus = cx.new(|_| Menus(row.clone()));
            Root::new(menus, window, cx)
        });
        let settle = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            for _ in 0..2 {
                cx.update(|window, cx| window.render_frame(cx));
            }
        };
        let press = |cx: &mut VisualTestContext, key: &str| {
            cx.update(|window, cx| {
                window.key_down(key, false, cx);
                window.key_up(key, cx);
            });
            settle(cx);
        };
        let asked = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| window.has_active_dialog(cx))
        };
        settle(cx);
        press(cx, "tab");
        let button = cx.update(|window, cx| window.focused(cx).expect("the button is a stop"));
        for (focus, key) in [(&button, "enter"), (&row, "shift-f10")] {
            cx.update(|window, cx| focus.focus(window, cx));
            settle(cx);
            press(cx, key);
            press(cx, "enter");
            assert!(asked(cx), "the item of the menu {key} opens asks");
            press(cx, "escape");
            assert!(!asked(cx));
            assert!(
                cx.update(|window, _| focus.is_focused(window)),
                "focus is back where {key} was pressed"
            );
        }
    }
}
