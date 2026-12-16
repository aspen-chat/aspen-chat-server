//! Deleting the account (`DeleteAccountButton`), after a confirmation saying what it does. It
//! takes a recent verification, and once it is done the account is signed out at home and
//! everywhere it signed in from there (`AccountsHandle::sign_out`), as the deployment has ended
//! every sign-in of the account; the root then shows the next account, or signing in.

use super::reauth::with_reauth;
use super::toast;
use crate::failure::failure_text;
use crate::root::AccountsHandle;
use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, me};
use aspen_client_io::Io;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::*;

/// Asks whether to delete the account, and deletes it when the person agrees and verifies.
/// `accounts` is the window's, holding it; `None` in a gate before its home opens, when it has
/// signed in nowhere else yet.
pub fn confirm(
    client: &Client,
    io: &Io,
    accounts: Option<&AccountsHandle>,
    window: &mut Window,
    cx: &mut App,
) {
    let (client, io, accounts) = (client.clone(), io.clone(), accounts.cloned());
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (client, io, accounts) = (client.clone(), io.clone(), accounts.clone());
        dialog
            .confirm()
            .title(tr::security::delete_account_confirm_heading())
            .description(tr::security::delete_account_explanation())
            .ok_text(tr::security::delete_account_action())
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(tr::security::cancel())
            .on_ok(move |_, window, cx| {
                delete(client.clone(), io.clone(), accounts.clone(), window, cx);
                true
            })
    });
}

fn delete(
    client: Client,
    io: Io,
    accounts: Option<AccountsHandle>,
    window: &mut Window,
    cx: &mut App,
) {
    window
        .spawn(cx, async move |cx| {
            let deleted = with_reauth(
                &client,
                &io,
                || client.call(operations::delete_user(&me())),
                cx,
            )
            .await;
            match deleted {
                Ok(Some(())) => {
                    let _ = cx.update(|window, cx| {
                        window.close_all_dialogs(cx);
                        match &accounts {
                            Some(accounts) => accounts.sign_out(accounts.account(), window, cx),
                            None => client.forget_session(),
                        }
                    });
                }
                Ok(None) => {}
                Err(error) => {
                    let said = failure_text(&error, client.base_url());
                    let _ = cx.update(|window, cx| toast(said, window, cx));
                }
            }
        })
        .detach();
}
