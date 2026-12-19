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
