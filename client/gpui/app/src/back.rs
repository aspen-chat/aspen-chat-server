//! What the platform's back gesture (Android's back button among them) does to what a phone shows
//! over a page: each thing open claims it (gpui-base's `claims_back`), and one gesture puts away
//! the front one alone, or does nothing over a dialog it does not close. With nothing open it is
//! the page's beneath: here the platform's, and in the app itself, where [`crate::Root`] goes back
//! through the places the reader came by, those are `examples/back.rs`'s to check.

use crate::calls::full_screen::Filling;
use crate::dialogs::{self, Enter};
use crate::named_menu::NamedContextMenu as _;
use crate::theme::{self, Choices};
use aspen_client_core::net::{
    Client, ClientOptions, MemoryDeviceCredentialStore, MemorySessionStore, UnrecordedSession,
};
use aspen_client_core::testing::{Script, ScriptedTransport, Solved, TestRuntime, problem};
use aspen_client_io::Io;
use gpui_kit::base::{Placement, claims_back};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Root, WindowExt as _, button::Button};
use gpui_kit::test::{TestQueryExt as _, TestSupportExt as _, TestWindowExt as _};
use gpui_kit::{
    App, AppContext as _, BackGestureEvent, BackGesturePhase, Context, Entity, InputEvent as _,
    InteractiveElement as _, IntoElement, Modifiers, MouseButton, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, WindowAppearance, div, point, px, size,
};
use std::rc::Rc;

/// Tells `window` of the back gesture's `phase`; whether something claimed it.
pub fn told(phase: BackGesturePhase, window: &mut Window, cx: &mut App) -> bool {
    let event = BackGestureEvent {
        phase,
        start_position: point(px(200.), px(400.)),
        progress: 0.,
    };
    window
        .dispatch_event(event.to_platform_input(), cx)
        .default_prevented
}

/// A back gesture made whole, or the back button pressed, as Android tells of either; whether
/// something claimed it, without which the system is left to answer it.
pub fn gone_back(window: &mut Window, cx: &mut App) -> bool {
    told(BackGesturePhase::Started, window, cx) && {
        told(BackGesturePhase::Committed, window, cx);
        true
    }
}

/// A page with a popover, a context menu, and a picture that can fill the window.
#[derive(Default)]
struct Page {
    filling: Filling,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = cx.entity();
        div()
            .size_full()
            .child(popover("popover"))
            .child(
                div()
                    .id("menued")
                    .size(px(100.))
                    .test_support()
                    .named_context_menu("Menu", |menu, _, _| menu.label("In the menu")),
            )
            .children(self.filling.overlay("filling", "Filling".into(), {
                move |window, cx| {
                    page.update(cx, |page, cx| {
                        page.filling.leave(window, cx);
                        cx.notify();
                    })
                }
            }))
    }
}

fn popover(id: &'static str) -> impl IntoElement {
    Popover::new(id)
        .trigger(Button::new("trigger").label("Open"))
        .child(div().id("in-popover").size(px(50.)).test_support())
}

/// A section over a list in a dialog, as Settings shows on one pane, with a popover of its own.
struct Section {
    shown: bool,
}

impl Render for Section {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shown {
            return div().id("list").size_4().test_support();
        }
        let section = cx.entity();
        div()
            .id("section")
            .child(claims_back(move |_, cx| {
                section.update(cx, |section, cx| {
                    section.shown = false;
                    cx.notify();
                })
            }))
            .child(popover("in-section"))
            .test_support()
    }
}

struct Phone<'a> {
    cx: &'a mut VisualTestContext,
    page: Entity<Page>,
}

fn phone(cx: &mut TestAppContext) -> Phone<'_> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        theme::apply(Choices::default(), WindowAppearance::Light, cx);
    });
    let page = cx.new(|_| Page::default());
    let shown = page.clone();
    let (_, cx) = cx.add_window_view(|window, cx| Root::new(shown, window, cx));
    cx.simulate_resize(size(px(400.), px(800.)));
    let mut phone = Phone { cx, page };
    phone.settle();
    phone
}

impl Phone<'_> {
    fn settle(&mut self) {
        self.cx.run_until_parked();
        for _ in 0..2 {
            self.cx.update(|window, cx| window.render_frame(cx));
        }
    }

    fn back(&mut self) -> bool {
        let claimed = self.cx.update(gone_back);
        self.settle();
        claimed
    }

    fn open_drawer(&mut self) {
        self.cx.update(|window, cx| {
            window.open_sheet_at(Placement::Right, cx, |sheet, _, _| sheet.title("Members"))
        });
        self.settle();
    }

    /// A dialog holding what is drawn as `id`, and a popover.
    fn open_dialog(&mut self, id: &'static str, dismissable: bool) {
        self.cx.update(|window, cx| {
            dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
                dialog
                    .title("A dialog")
                    .child(div().id(id).size_4().test_support())
                    .child(popover("in-dialog"))
                    .keyboard(dismissable)
            })
        });
        self.settle();
    }

    fn drawer(&mut self) -> bool {
        self.cx.update(|window, cx| window.has_active_sheet(cx))
    }

    fn drawn(&mut self, id: &'static str) -> bool {
        self.cx.update(|window, _| window.try_find(id).is_some())
    }

    /// Presses the popover's trigger drawn last, the front one.
    fn open_popover(&mut self) {
        let at = self.cx.update(|window, _| {
            let triggers = window.find_all_by_label("Open");
            triggers.last().expect("a trigger").bounds().center()
        });
        self.cx.simulate_click(at, Modifiers::default());
        self.settle();
        assert!(self.drawn("in-popover"));
    }
}

#[gpui_kit::test]
fn with_nothing_open_it_is_the_platforms(cx: &mut TestAppContext) {
    assert!(!phone(cx).back());
}

#[gpui_kit::test]
fn it_puts_the_drawer_away(cx: &mut TestAppContext) {
    let mut phone = phone(cx);
    phone.open_drawer();
    assert!(
        phone
            .cx
            .update(|window, cx| told(BackGesturePhase::Started, window, cx))
    );
    phone
        .cx
        .update(|window, cx| told(BackGesturePhase::Cancelled, window, cx));
    phone.settle();
    assert!(phone.drawer(), "a gesture let go of early changes nothing");
    assert!(phone.back());
    assert!(!phone.drawer());
    assert!(!phone.back(), "a drawer gone claims nothing");
}

/// Front to back: a popover in a dialog, the dialog over another, and the drawer beneath them.
#[gpui_kit::test]
fn it_puts_away_the_front_one_alone(cx: &mut TestAppContext) {
    let mut phone = phone(cx);
    phone.open_drawer();
    phone.open_dialog("beneath", true);
    phone.open_dialog("above", true);
    phone.open_popover();
    assert!(phone.back());
    assert!(!phone.drawn("in-popover"));
    let left = |phone: &mut Phone| (phone.drawer(), phone.drawn("beneath"), phone.drawn("above"));
    assert_eq!(left(&mut phone), (true, true, true));
    assert!(phone.back());
    assert_eq!(left(&mut phone), (true, true, false));
    assert!(phone.back());
    assert_eq!(left(&mut phone), (true, false, false));
    assert!(phone.back());
    assert_eq!(left(&mut phone), (false, false, false));
    assert!(!phone.back());
}

/// From a section to its list, which the dialog holds, before the dialog.
#[gpui_kit::test]
fn it_goes_back_within_a_dialog_first(cx: &mut TestAppContext) {
    let mut phone = phone(cx);
    let section = phone.cx.new(|_| Section { shown: true });
    phone.cx.update(|window, cx| {
        dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
            dialog.title("Settings").child(section.clone())
        })
    });
    phone.settle();
    phone.open_popover();
    let left = |phone: &mut Phone| ["in-popover", "section", "list"].map(|id| phone.drawn(id));
    assert_eq!(left(&mut phone), [true, true, false]);
    assert!(phone.back());
    assert_eq!(left(&mut phone), [false, true, false]);
    assert!(phone.back());
    assert_eq!(left(&mut phone), [false, false, true]);
    assert!(phone.back());
    assert_eq!(left(&mut phone), [false, false, false]);
    assert!(!phone.back());
}

/// What Escape does not close, the gesture does not either, nor what is beneath it, and the
/// platform does not hear of it.
#[gpui_kit::test]
fn a_dialog_to_be_answered_stays(cx: &mut TestAppContext) {
    let mut phone = phone(cx);
    phone.open_drawer();
    phone.open_dialog("asked", false);
    assert!(phone.back(), "claimed, or the app would leave the screen");
    assert!(phone.drawer() && phone.drawn("asked"));
}

/// A client of a deployment that refuses everything.
fn client(runtime: &Rc<TestRuntime>) -> Client {
    Client::new(ClientOptions {
        base_url: "https://chat.example.org".into(),
        loopback_plain_text: false,
        transport: Rc::new(ScriptedTransport(Script::new(|_| problem(500, "internal")))),
        runtime: runtime.clone(),
        sessions: Box::new(MemorySessionStore::default()),
        unrecorded_session: UnrecordedSession::Adopt,
        devices: Box::new(MemoryDeviceCredentialStore::default()),
        clock: None,
        solver: Rc::new(Solved(None)),
    })
    .unwrap()
}

/// The codes are shown once: gone, they are lost.
#[gpui_kit::test]
fn the_recovery_codes_stay(cx: &mut TestAppContext) {
    let mut phone = phone(cx);
    phone.open_drawer();
    let io = Io::new().unwrap();
    let client = client(&TestRuntime::new(0, 1.0));
    phone.cx.update(|window, cx| {
        crate::security::codes::show(&client, &io, vec!["aaaa-bbbb".into()], window, cx)
    });
    phone.settle();
    let shown = |phone: &mut Phone| {
        phone
            .cx
            .update(|window, _| window.try_find_by_label("aaaa-bbbb").is_some())
    };
    assert!(shown(&mut phone));
    for _ in 0..2 {
        assert!(phone.back());
        assert!(shown(&mut phone) && phone.drawer());
    }
}

/// Escape declines a call, and the gesture, which may be made by accident, leaves it ringing.
#[cfg(calls)]
#[gpui_kit::test]
fn an_incoming_call_rings_on(cx: &mut TestAppContext) {
    use aspen_client_core::i18n::tr;
    use aspen_client_core::net::{MemoryStorage, Spawn};
    use aspen_client_core::sync::Sync;
    use aspen_client_core::testing::Scripted;
    use aspen_wire::message_enum::VoiceRing;
    use aspen_wire::{ChannelId, UserId, VoiceSessionId};
    use std::cell::RefCell;
    use uuid::Uuid;

    let mut phone = phone(cx);
    let runtime = TestRuntime::new(0, 1.0);
    let executor = phone.cx.foreground_executor().clone();
    let spawn: Spawn = Rc::new(move |work| executor.spawn(work).detach());
    let sync = Sync::new(
        client(&runtime),
        runtime,
        Scripted::new([]),
        spawn,
        Rc::new(MemoryStorage::default()),
    )
    .unwrap();
    let session = VoiceSessionId(Uuid::from_u128(1));
    let ring = VoiceRing {
        session,
        user: UserId(Uuid::from_u128(2)),
        channel: ChannelId(Uuid::from_u128(3)),
        caller: UserId(Uuid::from_u128(4)),
        until: chrono::DateTime::<chrono::Utc>::MAX_UTC,
    };
    let answered = Rc::new(RefCell::new(None));
    phone.cx.update(|window, cx| {
        crate::calls::rings::incoming::open(
            &sync,
            (None, session),
            ring,
            answered.clone(),
            Rc::new(|_, _, _| {}),
            None,
            window,
            cx,
        );
    });
    phone.settle();
    let rings = |phone: &mut Phone| {
        phone
            .cx
            .update(|window, _| window.try_find_by_label(&tr::voice::decline()).is_some())
    };
    assert!(rings(&mut phone));
    for _ in 0..2 {
        assert!(phone.back());
        assert!(rings(&mut phone));
        assert_eq!(*answered.borrow(), None);
    }
    phone.cx.update(|window, cx| window.press("escape", cx));
    phone.settle();
    assert!(!rings(&mut phone));
    assert_eq!(*answered.borrow(), Some((None, session)));
}

#[gpui_kit::test]
fn it_puts_a_popover_away(cx: &mut TestAppContext) {
    let mut phone = phone(cx);
    phone.open_popover();
    assert!(phone.back());
    assert!(!phone.drawn("in-popover"));
    assert!(!phone.back());
}

#[gpui_kit::test]
fn it_puts_a_context_menu_away(cx: &mut TestAppContext) {
    let mut phone = phone(cx);
    let at = phone
        .cx
        .update(|window, _| window.find("menued").bounds().center());
    phone
        .cx
        .simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    phone
        .cx
        .simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    phone.settle();
    assert!(phone.drawn("popup-menu"));
    assert!(phone.back());
    assert!(!phone.drawn("popup-menu"));
    assert!(!phone.back());
}

/// A call's picture, or a message's video, made full screen.
#[gpui_kit::test]
fn it_leaves_full_screen(cx: &mut TestAppContext) {
    let mut phone = phone(cx);
    let page = phone.page.clone();
    phone.cx.update(|window, cx| {
        page.update(cx, |page, cx| {
            page.filling.enter(window, cx);
            cx.notify();
        })
    });
    phone.settle();
    assert!(phone.cx.update(|window, _| window.is_fullscreen()));
    assert!(phone.back());
    assert!(!phone.cx.update(|window, _| window.is_fullscreen()));
    assert!(!phone.back());
}
