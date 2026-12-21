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

    /// What holds a scroller beside something that stays, and so is as tall whatever the scroller
    /// holds: the rest of a screen the dialog fills, and `height` in any other.
    fn stands_in_large(self, height: impl Into<Length> + Clone) -> Self {
        if touch_only() {
            self.fills_large()
        } else {
            self.h(height)
        }
    }
}

impl<E: Styled> InLargeDialog for E {}

#[cfg(test)]
mod tests {
    use super::{Enter, InLargeDialog as _, LargeDialog as _, open};
    use crate::layout::testing::TouchOnly;
    use gpui_kit::base::LayoutDirection;
    use gpui_kit::component::button::Button;
    use gpui_kit::component::{Root, WindowExt as _, v_flex};
    use gpui_kit::test::{TestSupportExt as _, TestWindowExt as _};
    use gpui_kit::{
        AppContext as _, Bounds, Context, Empty, FocusHandle, InteractiveElement as _, IntoElement,
        ParentElement as _, Pixels, Point, Render, Size, StatefulInteractiveElement as _,
        Styled as _, TestAppContext, TextAlign, VisualTestContext, Window, canvas, div, px, size,
    };

    use std::cell::RefCell;
    use std::rc::Rc;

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

    /// A dialog's text starts at the right in a right-to-left interface, as the window's does.
    #[gpui_kit::test]
    fn a_dialogs_text_starts_where_the_windows_does(cx: &mut TestAppContext) {
        let cx = phone(cx);
        for (direction, start) in [
            (LayoutDirection::Ltr, TextAlign::Left),
            (LayoutDirection::Rtl, TextAlign::Right),
        ] {
            cx.update(|_, cx| direction.set_global(cx));
            let painted = Rc::new(RefCell::new(None));
            let seen = painted.clone();
            cx.update(|window, cx| {
                open(window, cx, Enter::Nothing, move |dialog, _, _| {
                    let seen = seen.clone();
                    dialog.title("A dialog").child(
                        canvas(
                            |_, _, _| (),
                            move |_, (), window, _| {
                                *seen.borrow_mut() = Some(window.text_style().text_align);
                            },
                        )
                        .size_4(),
                    )
                })
            });
            cx.run_until_parked();
            assert_eq!(painted.take(), Some(start));
            cx.update(|window, cx| window.close_dialog(cx));
            cx.run_until_parked();
        }
    }

    /// Enter presses what has the focus, as it does in a page, and does what the dialog's
    /// [`Enter`] says only from what it does not press.
    #[gpui_kit::test]
    fn enter_presses_what_has_the_focus(cx: &mut TestAppContext) {
        let cx = phone(cx);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let focus: [FocusHandle; 3] =
            std::array::from_fn(|_| cx.update(|_, cx| cx.focus_handle().tab_stop(true)));
        let hears = |what: &'static str| {
            let heard = heard.clone();
            move || heard.borrow_mut().push(what)
        };
        let (submits, button, row) = (hears("submitted"), hears("button"), hears("row"));
        let handles = focus.clone();
        cx.update(|window, cx| {
            let enter = Enter::Submits(Rc::new(move |_, _| submits()));
            open(window, cx, enter, move |dialog, _, _| {
                let (button, row) = (button.clone(), row.clone());
                dialog
                    .title("A dialog")
                    .child(div().id("field").size_4().track_focus(&handles[0]))
                    .child(
                        Button::new("button")
                            .label("A button")
                            .track_focus(&handles[1])
                            .on_click(move |_, _, _| button()),
                    )
                    .child(
                        div()
                            .id("row")
                            .size_4()
                            .track_focus(&handles[2])
                            .on_click(move |_, _, _| row()),
                    )
            })
        });
        for (at, expected) in ["submitted", "button", "row"].into_iter().enumerate() {
            cx.update(|window, cx| window.focus(&focus[at], cx));
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.press("enter", cx);
            });
            assert_eq!(heard.take(), [expected]);
        }
    }
}
