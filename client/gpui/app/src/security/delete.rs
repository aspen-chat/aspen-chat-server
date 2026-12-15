//! Deleting the account (`DeleteAccountButton`), after a confirmation saying what it does. It
//! takes a recent verification, and once it is done the session is forgotten here, as the
//! deployment has ended every sign-in of the account; the root then shows signing in.

use super::reauth::with_reauth;
use super::toast;
use crate::failure::failure_text;
use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, me};
use aspen_client_io::Io;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::*;

/// Asks whether to delete the account, and deletes it when the person agrees and verifies.
pub fn confirm(client: &Client, io: &Io, window: &mut Window, cx: &mut App) {
    let (client, io) = (client.clone(), io.clone());
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (client, io) = (client.clone(), io.clone());
        dialog
            .confirm()
            .title(tr::security::delete_account_confirm_heading())
            .description(tr::security::delete_account_explanation())
            .ok_text(tr::security::delete_account_action())
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(tr::security::cancel())
            .on_ok(move |_, window, cx| {
                delete(client.clone(), io.clone(), window, cx);
                true
            })
    });
}

fn delete(client: Client, io: Io, window: &mut Window, cx: &mut App) {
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
                    let _ = cx.update(|window, cx| window.close_all_dialogs(cx));
                    client.forget_session();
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
