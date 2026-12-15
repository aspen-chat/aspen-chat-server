//! Why the user's call ended, when they did not end it and need telling (`VoiceEndedDialog.tsx`):
//! the server ended it for sitting a day with only them in it, a moderator removed them, or they
//! may no longer be in it. A lost or removed voice server is rejoined on its own and says
//! nothing. Closing the dialog, however it is closed, is the user's acknowledgement
//! (`Calls::acknowledge_end`), and the engine then forgets the reason.

use super::live::Calls;
use aspen_client_core::i18n::tr;
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use voice_client::state::EndedReason;

/// Opens the dialog for the reason the call ended, once for each end; called whenever the
/// account's call changes.
pub fn show(calls: &Entity<Calls>, window: &mut Window, cx: &mut App) {
    let Some(reason) = calls.update(cx, |calls, _| calls.take_unshown_end()) else {
        return;
    };
    let (heading, hint) = match reason {
        EndedReason::Kicked => (tr::voice::kicked_heading(), tr::voice::kicked_hint()),
        EndedReason::AccessLost => (
            tr::voice::access_lost_heading(),
            tr::voice::access_lost_hint(),
        ),
        EndedReason::Idle => (
            tr::voice::idle_ended_heading(),
            tr::voice::idle_ended_hint(),
        ),
    };
    let calls = calls.clone();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let calls = calls.clone();
        dialog
            .title(heading.clone())
            .description(hint.clone())
            .ok_text(tr::close())
            .on_close(move |_, _, cx| calls.read(cx).acknowledge_end())
    });
}
