//! Deleting the account (`DeleteAccountButton`), after the confirmation (`confirm::open`) saying
//! what it does. It takes a recent verification, and once it is done the account is signed out at
//! home and everywhere it signed in from there (`AccountsHandle::sign_out`), as the deployment
//! has ended every sign-in of the account; the root then shows the next account, or signing in.

use super::reauth::with_reauth;
use crate::confirm::{Confirm, Run};
use crate::root::AccountsHandle;
use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, me};
use aspen_client_io::Io;
use futures::FutureExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use std::rc::Rc;

/// Asks whether to delete the account, and deletes it when the person agrees and verifies.
/// `accounts` is the window's, holding it; `None` in a gate before its home opens, when it has
/// signed in nowhere else yet. `owns_none` says the account is in no community, so the
/// confirmation tells of no communities' ownership.
pub fn confirm(
    client: &Client,
    io: &Io,
    accounts: Option<&AccountsHandle>,
    owns_none: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let (held, io, accounts) = (client.clone(), io.clone(), accounts.cloned());
    let run: Run = Rc::new(move |mut cx| {
        let (client, io, accounts) = (held.clone(), io.clone(), accounts.clone());
        async move {
            let delete = || client.call(operations::delete_user(&me()));
            // Not verifying leaves the account as it was, and the dialog closes.
            if with_reauth(&client, &io, delete, &mut cx).await?.is_some() {
                let _ = cx.update(|window, cx| {
                    window.close_all_dialogs(cx);
                    match &accounts {
                        Some(accounts) => accounts.sign_out(accounts.account(), window, cx),
                        None => client.forget_session(),
                    }
                });
            }
            Ok(())
        }
        .boxed_local()
    });
    let confirm = Confirm::running(
        client.base_url(),
        if owns_none {
            tr::security::delete_account_explanation_owning_none()
        } else {
            tr::security::delete_account_explanation()
        }
        .into(),
        tr::security::delete_account_action().into(),
        None,
        run,
    );
    crate::confirm::open(
        tr::security::delete_account_confirm_heading().into(),
        confirm,
        window,
        cx,
    );
}
