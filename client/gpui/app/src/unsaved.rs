//! Keeps a dialog with a Save button from losing what was typed into it
//! (`UnsavedChangesGuard.tsx`): asked to close (its X, Escape, or a press beside it) while its
//! form holds changes not yet saved, it asks whether to discard them, and stays until the reader
//! says so. Every dialog whose form saves is opened through [`open`], its form saying whether it
//! holds anything unsaved through [`Unsaved`].
//!
//! Each such close goes through the dialog's `on_cancel`, which the guard answers; a form that
//! closes itself after a successful save calls `close_dialog`, which does not ask, since the form
//! still differs from the record until the deployment's event reaches it. A Cancel button inside
//! a form would close it by dispatching `Cancel`, as Escape does, so that it asks too.

use crate::confirm::{Confirm, Done};
use crate::dialogs::{self, Enter};
use aspen_client_core::i18n::tr;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dialog::{Dialog, DialogId};
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// A form inside a dialog that saves.
pub trait Unsaved: 'static {
    /// Whether it holds changes the reader made that are not yet saved.
    fn unsaved(&self, cx: &App) -> bool;
}

/// Opens a dialog over `form`, which `build` titles, sizes, and fills as `open_dialog`'s builder
/// does, where Enter does what `enter` says, asking before it closes on changes `form` holds
/// unsaved.
pub fn open<F: Unsaved>(
    form: &Entity<F>,
    enter: Enter,
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
) -> DialogId {
    let opened: Rc<Cell<Option<DialogId>>> = Rc::default();
    let form = form.downgrade();
    let id = dialogs::open(window, cx, enter, {
        let opened = opened.clone();
        move |dialog, window, cx| {
            let (opened, form) = (opened.clone(), form.clone());
            build(dialog, window, cx).on_cancel(move |_, window, cx| {
                let unsaved = form.upgrade().is_some_and(|form| form.read(cx).unsaved(cx));
                match opened.get() {
                    Some(id) if unsaved => {
                        ask(id, window, cx);
                        false
                    }
                    Some(_) | None => true,
                }
            })
        }
    });
    opened.set(Some(id));
    id
}

/// Asks whether to discard what the dialog `id` holds unsaved, and closes it if the reader says
/// so. Dismissing the question keeps the dialog as it was.
fn ask(id: DialogId, window: &mut Window, cx: &mut App) {
    // Once this question has closed, so the dialog it asked about is the top one again and gives
    // the focus back to what opened it.
    let discard: Done = Rc::new(move |window, cx| window.close_dialog_by_id(id, cx));
    let question = Confirm::local(
        tr::unsaved::explanation().into(),
        tr::unsaved::discard().into(),
        discard,
    );
    crate::confirm::open(tr::unsaved::heading().into(), question, window, cx);
}
