//! The one confirmation asked before something hard to take back (`ConfirmModal.tsx`): a dialog
//! titled by the question, saying what the action does, whose one button, in the danger colour,
//! does it. It closes once the action is done and says why inline when it could not. Like every
//! modal it closes by its X, Escape, or a press beside it, and has no Cancel of its own
//! (client/AGENTS.md, Menus and modals).

use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::manage::{Send, failed, hint};
use aspen_client_core::net::Error;
use aspen_client_core::sync::Sync;
use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;

/// What the button does, given the dialog's window. A failure is said in the dialog, which
/// stays open.
pub type Run = Rc<dyn Fn(AsyncWindowContext) -> LocalBoxFuture<'static, Result<(), Error>>>;

/// What follows a dialog's work once it is done.
pub type Done = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the confirmation holds: what it says, and what its button does.
pub struct Confirm {
    hint: SharedString,
    button: SharedString,
    /// The button's label while its work runs; `None` keeps its own, as `ConfirmModal` does.
    busy: Option<SharedString>,
    /// The deployment the work asks, by whose address its failures are told.
    base_url: String,
    run: Run,
    /// What follows once the work is done and the dialog closed.
    done: Option<Done>,
    pending: bool,
    error: Option<String>,
}

impl Confirm {
    /// Asks before `work`, which `sync`'s deployment is asked to do.
    pub fn new(
        sync: &Sync,
        hint: SharedString,
        button: SharedString,
        busy: Option<SharedString>,
        work: Send<()>,
    ) -> Self {
        let held = sync.clone();
        let run: Run = Rc::new(move |_| work(held.clone(), ()));
        Confirm::running(sync.client().base_url(), hint, button, busy, run)
    }

    /// Asks before `run`, whose failures are told as the deployment at `base_url`'s.
    pub fn running(
        base_url: &str,
        hint: SharedString,
        button: SharedString,
        busy: Option<SharedString>,
        run: Run,
    ) -> Self {
        Confirm {
            hint,
            button,
            busy,
            base_url: base_url.to_owned(),
            run,
            done: None,
            pending: false,
            error: None,
        }
    }

    /// Asks before `act`, done here at once, which cannot fail.
    pub fn local(hint: SharedString, button: SharedString, act: Done) -> Self {
        let run: Run = Rc::new(|_| futures::future::ready(Ok(())).boxed_local());
        Confirm::running("", hint, button, None, run).then(act)
    }

    /// Runs `done` once the work is done.
    pub fn then(mut self, done: Done) -> Self {
        self.done = Some(done);
        self
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        let work = (self.run)(window.to_async(cx));
        // Held apart from the dialog, which may be dismissed while the work is on its way: what
        // follows the work follows it whether or not the dialog is still open.
        let then = self.done.clone();
        cx.spawn_in(window, async move |confirm, cx| {
            let done = work.await;
            let succeeded = done.is_ok();
            let _ = confirm.update_in(cx, |confirm, window, cx| match done {
                Ok(()) => window.close_dialog(cx),
                Err(error) => {
                    confirm.pending = false;
                    confirm.error = Some(failure_text(&error, &confirm.base_url));
                    cx.notify();
                }
            });
            if succeeded && let Some(then) = then {
                let _ = cx.update(|window, cx| then(window, cx));
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for Confirm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(hint(self.hint.clone(), cx))
            .children(failed("confirm-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("confirm")
                        .danger()
                        .disabled(self.pending)
                        .label(match (&self.busy, self.pending) {
                            (Some(busy), true) => busy.clone(),
                            (Some(_), false) | (None, _) => self.button.clone(),
                        })
                        .on_click(
                            cx.listener(|confirm, _, window, cx| confirm.confirm(window, cx)),
                        ),
                ),
            )
    }
}

/// Opens the confirmation titled `title`.
pub fn open(title: SharedString, confirm: Confirm, window: &mut Window, cx: &mut App) -> DialogId {
    let confirm = cx.new(|_| confirm);
    dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog.title(title.clone()).child(confirm.clone())
    })
}
