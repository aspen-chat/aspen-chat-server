//! Managing and moderating a community: the items its channels' and categories' menus add, the
//! dialogs they and the sidebar open (`features/channels` and `features/community-settings` in
//! the TypeScript client), and the forms those share. What each offers follows what the caller
//! may do (`CommunityAccess`); the server checks every request itself.

pub mod access;
pub mod add;
pub mod bans;
pub mod colors;
pub mod menus;
pub mod picker;
pub mod report;
pub mod search;
pub mod settings;
pub mod warning;

use crate::dialogs::{self, Enter};
use crate::failure::{failure_text, say_failure};
use aspen_client_core::net::Error;
use aspen_client_core::sync::Sync;
use futures::future::LocalBoxFuture;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;

/// What a form sends: a request made from the sync and what was typed, answering when done.
pub type Send<T> = Rc<dyn Fn(Sync, T) -> LocalBoxFuture<'static, Result<(), Error>>>;

/// Runs `work`, a request asked for from a menu, saying in a toast why it failed, as the menu,
/// closed once its item was chosen, cannot.
pub fn from_menu(
    sync: &Sync,
    window: &mut Window,
    cx: &mut App,
    work: impl FnOnce(Sync) -> LocalBoxFuture<'static, Result<(), Error>> + 'static,
) {
    let sync = sync.clone();
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = work(sync.clone()).await {
                let _ = cx.update(|window, cx| say_failure(&sync, &error, window, cx));
            }
        })
        .detach();
}

/// An alert under a form, saying why its last try failed.
pub(crate) fn failed(
    id: impl Into<ElementId>,
    error: Option<String>,
    cx: &App,
) -> Option<AnyElement> {
    let theme = cx.theme();
    error.map(|error| {
        div()
            .id(id)
            .test_support()
            .role(Role::Alert)
            .aria_label(error.clone())
            .text_sm()
            .text_color(theme.danger)
            .child(error)
            .into_any_element()
    })
}

/// A field's label over it.
pub(crate) fn labelled(label: SharedString, field: impl IntoElement) -> Div {
    v_flex()
        .gap_1()
        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label))
        .child(field)
}

/// A muted line of help.
pub(crate) fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// A form of one name: renaming a channel or category. Its button sends what was typed,
/// trimmed, once it is not empty and differs from what it was; the dialog closes once that
/// is done, and stays open saying why it was refused.
pub struct NameForm {
    sync: Sync,
    label: SharedString,
    button: SharedString,
    busy: SharedString,
    was: String,
    input: Entity<InputState>,
    send: Send<String>,
    pending: bool,
    error: Option<String>,
    _events: Subscription,
}

impl crate::unsaved::Unsaved for NameForm {
    fn unsaved(&self, cx: &App) -> bool {
        self.name(cx) != self.was
    }
}

impl NameForm {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sync: Sync,
        label: SharedString,
        button: SharedString,
        busy: SharedString,
        was: String,
        send: Send<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |input, cx| {
            input.set_value(was.clone(), window, cx);
            input.focus(window, cx);
        });
        let events = cx.subscribe_in(&input, window, |form, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => form.submit(window, cx),
                // What was refused is being corrected: the refusal no longer applies.
                InputEvent::Change => form.error = None,
                InputEvent::Focus | InputEvent::Blur => {}
            }
            cx.notify();
        });
        NameForm {
            sync,
            label,
            button,
            busy,
            was,
            input,
            send,
            pending: false,
            error: None,
            _events: events,
        }
    }

    fn name(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    fn ready(&self, cx: &App) -> bool {
        let name = self.name(cx);
        !self.pending && !name.is_empty() && name != self.was
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        self.pending = true;
        self.error = None;
        let work = (self.send)(self.sync.clone(), self.name(cx));
        cx.spawn_in(window, async move |form, cx| {
            let sent = work.await;
            let _ = form.update_in(cx, |form, window, cx| match sent {
                Ok(()) => window.close_dialog(cx),
                Err(error) => {
                    form.pending = false;
                    form.error = Some(failure_text(&error, form.sync.client().base_url()));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for NameForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.ready(cx);
        v_flex()
            .gap_3()
            .child(labelled(
                self.label.clone(),
                Input::new(&self.input).aria_label(self.label.clone()),
            ))
            .children(failed("name-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("name-save")
                        .primary()
                        .label(if self.pending {
                            self.busy.clone()
                        } else {
                            self.button.clone()
                        })
                        .disabled(!ready)
                        .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
                ),
            )
    }
}

/// Asks before something that cannot be undone, saying what it does; its button does it, and
/// the dialog closes once that is done. The dialog's X closes it without doing anything.
pub struct Confirm {
    sync: Sync,
    hint: SharedString,
    button: SharedString,
    /// The button's label while its work runs; `None` keeps its own, as `ConfirmModal` does.
    busy: Option<SharedString>,
    work: Send<()>,
    /// What follows once the work is done and the dialog closed.
    done: Option<Done>,
    pending: bool,
    error: Option<String>,
}

/// What follows a dialog's work once it is done.
pub type Done = Rc<dyn Fn(&mut Window, &mut App)>;

impl Confirm {
    pub fn new(
        sync: Sync,
        hint: SharedString,
        button: SharedString,
        busy: Option<SharedString>,
        work: Send<()>,
    ) -> Self {
        Confirm {
            sync,
            hint,
            button,
            busy,
            work,
            done: None,
            pending: false,
            error: None,
        }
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
        let work = (self.work)(self.sync.clone(), ());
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
                    confirm.error = Some(failure_text(&error, confirm.sync.client().base_url()));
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

/// Opens a dialog titled `title` over `view`, where Enter does what `enter` says.
pub fn open<V: Render>(
    title: SharedString,
    view: Entity<V>,
    enter: Enter,
    window: &mut Window,
    cx: &mut App,
) {
    dialogs::open(window, cx, enter, move |dialog, _, _| {
        dialog.title(title.clone()).child(view.clone())
    });
}

/// Opens a dialog that asks for one name.
#[allow(clippy::too_many_arguments)]
pub fn open_name_form(
    sync: &Sync,
    title: SharedString,
    label: SharedString,
    button: SharedString,
    was: String,
    send: Send<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let sync = sync.clone();
    let busy: SharedString = aspen_client_core::i18n::tr::community_settings::saving().into();
    let form = cx.new(|cx| NameForm::new(sync, label, button, busy, was, send, window, cx));
    let guarded = form.clone();
    let enter = Enter::InFields;
    crate::unsaved::open(&guarded, enter, window, cx, move |dialog, _, _| {
        dialog.title(title.clone()).child(form.clone())
    });
}

/// Opens a dialog that asks before `work`, which its button, labelled `button`, does; `busy`
/// labels the button while the work runs, `None` keeping `button`.
#[allow(clippy::too_many_arguments)]
pub fn open_confirm(
    sync: &Sync,
    title: SharedString,
    hint: SharedString,
    button: SharedString,
    busy: Option<SharedString>,
    work: Send<()>,
    window: &mut Window,
    cx: &mut App,
) {
    let confirm = cx.new(|_| Confirm::new(sync.clone(), hint, button, busy, work));
    open(title, confirm, Enter::Nothing, window, cx);
}

/// Opens a dialog that asks before `work`, as [`open_confirm`] does, and runs `done` once the
/// work is done: reading again what the work changed.
#[allow(clippy::too_many_arguments)]
pub fn open_confirm_then(
    sync: &Sync,
    title: SharedString,
    hint: SharedString,
    button: SharedString,
    busy: Option<SharedString>,
    work: Send<()>,
    done: Done,
    window: &mut Window,
    cx: &mut App,
) {
    let confirm = cx.new(|_| Confirm::new(sync.clone(), hint, button, busy, work).then(done));
    open(title, confirm, Enter::Nothing, window, cx);
}
