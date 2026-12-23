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
use gpui_kit::component::dialog::{Dialog, DialogId};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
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
        let dialog = build(dialog.centered(), window, cx);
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

/// How wide a [`PlanesDialog`] is drawn, at most, as the TypeScript client's frames for planes are.
#[derive(Clone, Copy)]
pub(crate) enum PlanesFrame {
    /// Planes one under another (`planesModalClass`, 28rem).
    Narrow,
    /// Planes side by side (`widePlanesModalClass`, 48rem).
    Wide,
    /// Planes in three columns (`columnPlanesModalClass`, 72rem).
    Columns,
}

impl PlanesFrame {
    pub(crate) fn width(self, window: &Window) -> Pixels {
        window.rem_size()
            * match self {
                Self::Narrow => 28.,
                Self::Wide => 48.,
                Self::Columns => 72.,
            }
    }
}

/// A dialog of several sections each drawn as a plane raised off its ground (`planesModalClass`),
/// which is then the page's plainer ground, so the eye finds where one ends and the next begins.
pub trait PlanesDialog {
    fn holds_planes(self, cx: &App) -> Self;
}

impl PlanesDialog for Dialog {
    fn holds_planes(self, cx: &App) -> Self {
        self.bg(cx.theme().background)
    }
}

/// A section, or a list, drawn as a plane raised off a [`PlanesDialog`]'s ground, its contents in a
/// column (`planeClass`).
pub(crate) fn plane(cx: &App) -> Div {
    plane_surface(v_flex().gap_3(), cx)
}

/// `element` drawn as a plane, laying out its contents itself, as a row of a list does
/// (`planeSurfaceClass`).
pub(crate) fn plane_surface<E: Styled>(element: E, cx: &App) -> E {
    element
        .px_3()
        .py_1p5()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .shadow_sm()
}

/// One of the things a stepped dialog offers first, as a button across it: its title over what
/// it does (`OptionButton`).
pub(crate) fn option_button(
    id: impl Into<ElementId>,
    title: String,
    help: String,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (pointed, accent) = (theme.accent, theme.primary);
    v_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(title.clone())
        .aria_description(help.clone())
        .gap_1()
        .px_4()
        .py_3()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .cursor_pointer()
        .tab_index(0)
        .hover(move |option| option.bg(pointed).border_color(accent))
        .focus_visible(move |option| option.bg(pointed).border_color(accent))
        .child(div().font_weight(FontWeight::MEDIUM).child(title))
        .child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(help),
        )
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
    use crate::background::{Leaving, ask_before_leaving};
    use crate::layout::testing::TouchOnly;
    use crate::manage::report::{ReportTarget, open_report};
    use crate::named_menu::{NamedContextMenu as _, NamedDropdownMenu as _};
    use aspen_client_core::i18n::tr;
    use aspen_client_core::net::{
        Client, ClientOptions, MemoryDeviceCredentialStore, MemorySessionStore, MemoryStorage,
        Session, SessionStore as _, UnrecordedSession,
    };
    use aspen_client_core::sync::Sync;
    use aspen_client_core::testing::{
        Script, Scripted, ScriptedTransport, Solved, TestRuntime, json, path, problem,
    };
    use gpui_kit::base::LayoutDirection;
    use gpui_kit::component::button::Button;
    use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
    use gpui_kit::component::{Root, WindowExt as _, v_flex};
    use gpui_kit::test::{
        TestEventExt as _, TestQueryExt as _, TestSupportExt as _, TestWindowExt as _,
    };
    use gpui_kit::{
        AppContext as _, Bounds, Context, Empty, FocusHandle, InteractiveElement as _, IntoElement,
        ParentElement as _, Pixels, Point, Render, Role, Size, StatefulInteractiveElement as _,
        Styled as _, TestAppContext, TextAlign, VisualTestContext, Window, canvas, div, px, size,
    };

    use serde_json::json;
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
                        .named_menu("More", move |menu, _, _| asks(menu)),
                )
                .child(
                    div()
                        .id("row")
                        .track_focus(&self.0)
                        .size_4()
                        .named_context_menu("Row", move |menu, _, _| asks(menu)),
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
        let asked =
            |cx: &mut VisualTestContext| cx.update(|window, cx| window.has_active_dialog(cx));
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
        let focus: [FocusHandle; 4] =
            std::array::from_fn(|_| cx.update(|_, cx| cx.focus_handle().tab_stop(true)));
        let hears = |what: &'static str| {
            let heard = heard.clone();
            move || heard.borrow_mut().push(what)
        };
        let (submits, button, row) = (hears("submitted"), hears("button"), hears("row"));
        let check_box = hears("check box");
        let handles = focus.clone();
        cx.update(|window, cx| {
            let enter = Enter::Submits(Rc::new(move |_, _| submits()));
            open(window, cx, enter, move |dialog, _, _| {
                let (button, row, check_box) = (button.clone(), row.clone(), check_box.clone());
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
                    .child(
                        div()
                            .id("check-box")
                            .role(Role::CheckBox)
                            .size_4()
                            .track_focus(&handles[3])
                            .on_click(move |_, _, _| check_box()),
                    )
            })
        });
        for (at, expected) in ["submitted", "button", "row", "submitted"]
            .into_iter()
            .enumerate()
        {
            cx.update(|window, cx| window.focus(&focus[at], cx));
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.press("enter", cx);
            });
            assert_eq!(heard.take(), [expected]);
        }
    }

    /// Opens a window of the app's look over [`Beneath`].
    fn app_window(cx: &mut TestAppContext) -> &mut VisualTestContext {
        let cx = phone(cx);
        cx.update(|_, cx| {
            crate::theme::apply(Default::default(), gpui_kit::WindowAppearance::Light, cx)
        });
        cx
    }

    /// Tabs to the open dialog's button of label `label` and presses Enter.
    fn enter_on(label: &str, cx: &mut VisualTestContext) {
        for _ in 0..16 {
            cx.run_until_parked();
            let focused = cx.update(|window, cx| {
                window.render_frame(cx);
                let button = window
                    .find_all_by_label(label)
                    .into_iter()
                    .find(|named| named.role() == Some(Role::Button))
                    .unwrap_or_else(|| panic!("no button {label:?}"));
                button.focused() == Some(true)
            });
            if focused {
                cx.update(|window, cx| window.press("enter", cx));
                cx.run_until_parked();
                return;
            }
            cx.update(|window, cx| window.press("tab", cx));
        }
        panic!("Tab does not reach {label:?}");
    }

    fn dialog_open(cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.has_active_dialog(cx)
        })
    }

    /// Enter on a button of a dialog does what that button does and nothing else, in every kind of
    /// dialog the app opens: each [`Enter`], a [`crate::confirm`]ation, the report form, whose
    /// Enter sends it, and the question before leaving, whose Enter leaves.
    #[gpui_kit::test]
    fn enter_on_a_button_does_what_that_button_does(cx: &mut TestAppContext) {
        let cx = app_window(cx);
        let heard: Rc<RefCell<Vec<&'static str>>> = Rc::default();
        let hears = |what: &'static str| {
            let heard = heard.clone();
            move || heard.borrow_mut().push(what)
        };
        // gpui-kit's own word for the X, which the app gives its own when it opens.
        let close = "Close";

        for kind in ["submits", "in fields", "nothing"] {
            let submits = hears("submitted");
            let enter = match kind {
                "submits" => Enter::Submits(Rc::new(move |_, _| submits())),
                "in fields" => Enter::InFields,
                _ => Enter::Nothing,
            };
            let other = hears("other");
            cx.update(|window, cx| {
                open(window, cx, enter, move |dialog, _, _| {
                    let other = other.clone();
                    dialog.title("A dialog").child(
                        Button::new("other")
                            .label("Other")
                            .on_click(move |_, _, _| other()),
                    )
                })
            });
            enter_on("Other", cx);
            assert_eq!(heard.take(), ["other"], "{kind}");
            assert!(
                dialog_open(cx),
                "{kind}: a button that is no Close closed it"
            );
            enter_on(close, cx);
            assert_eq!(heard.take(), [""; 0], "{kind}: Close did something else");
            assert!(!dialog_open(cx), "{kind}: Close left it open");
        }

        for (button, expected) in [(close, &[][..]), ("Remove", &["removed"])] {
            let removed = hears("removed");
            let act: crate::confirm::Done = Rc::new(move |_, _| removed());
            let confirm = crate::confirm::Confirm::local("Remove it?".into(), "Remove".into(), act);
            cx.update(|window, cx| crate::confirm::open("Remove".into(), confirm, window, cx));
            enter_on(button, cx);
            assert_eq!(heard.take(), expected, "the confirmation's {button}");
            assert!(!dialog_open(cx), "the confirmation's {button} left it open");
        }

        let (sync, script) = reporting();
        let reports = || {
            let sent = script.paths();
            sent.iter().filter(|path| **path == REPORTS).count()
        };
        for (button, expected) in [(close, 0), (&*tr::reports::send(), 1)] {
            let target = ReportTarget::Message(serde_json::from_value(json!(MESSAGE)).unwrap());
            cx.update(|window, cx| open_report(&sync, target, window, cx));
            enter_on(&tr::reports::category_label(), cx);
            assert_eq!(reports(), 0, "opening the categories sent the report");
            // Chosen, the report is ready, and Enter in the form would send it.
            cx.simulate_keystrokes("down enter");
            enter_on(button, cx);
            assert_eq!(reports(), expected, "the report's {button}");
            assert!(!dialog_open(cx), "the report's {button} left it open");
        }

        for (button, windows) in [
            (tr::pending::leave_stay(), 1),
            (tr::pending::leave_quit(), 0),
        ] {
            cx.update(|window, cx| ask_before_leaving(Leaving::Close, window, cx));
            enter_on(&button, cx);
            assert_eq!(
                cx.windows().len(),
                windows,
                "the leaving question's {button}"
            );
            if windows > 0 {
                assert!(!dialog_open(cx), "{button} left the question open");
            }
        }
    }

    const MESSAGE: &str = "eeeeeeee-eeee-7eee-8eee-000000000001";
    const REPORTS: &str = "/api/v1/messages/eeeeeeee-eeee-7eee-8eee-000000000001/reports";

    /// An account of a deployment that has one category of report and takes every one, and what it
    /// was asked.
    fn reporting() -> (Sync, Rc<Script>) {
        let script = Script::new(|request| match path(request).as_str() {
            "/api/v1/report-categories" => json(
                200,
                json!({ "data": [{
                    "id": "dddddddd-dddd-7ddd-8ddd-000000000001", "builtin": "spam",
                    "name": "Spam", "description": null, "hidden": false,
                }] }),
            ),
            REPORTS => json(
                201,
                json!({ "id": MESSAGE, "createdAt": "2026-12-20T00:00:00Z" }),
            ),
            _ => problem(404, "notFound"),
        });
        let runtime = TestRuntime::new(0, 1.0);
        let sessions = MemorySessionStore::default();
        sessions.save(&Session {
            user_id: serde_json::from_value(json!("11111111-1111-7111-8111-000000000001")).unwrap(),
            refresh_token: "refresh".into(),
            session_token: "token".into(),
            session_token_expires: "2030-01-01T00:00:00Z".into(),
            two_factor_enrollment_required: false,
            email_verification_required: false,
            server: None,
        });
        let client = Client::new(ClientOptions {
            base_url: "https://chat.example.org".into(),
            loopback_plain_text: false,
            transport: Rc::new(ScriptedTransport(script.clone())),
            runtime: runtime.clone(),
            sessions: Box::new(sessions),
            unrecorded_session: UnrecordedSession::Adopt,
            devices: Box::new(MemoryDeviceCredentialStore::default()),
            clock: None,
            solver: Rc::new(Solved(None)),
        })
        .unwrap();
        let sync = Sync::new(
            client,
            runtime,
            Scripted::new([]),
            Rc::new(|_| {}),
            Rc::new(MemoryStorage::default()),
        )
        .unwrap();
        (sync, script)
    }
}
