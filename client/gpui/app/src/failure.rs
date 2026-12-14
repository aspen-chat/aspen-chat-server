//! What a failed request says to the person who made it (`aspen_client_core::net::failure_text`).

use aspen_client_core::net::Error;
use aspen_client_core::sync::Sync;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, Window};

pub use aspen_client_core::net::failure_text;

/// Says why something asked from a menu failed, in a toast, as the menu, closed once its item
/// was chosen, cannot.
pub fn say_failure(sync: &Sync, error: &Error, window: &mut Window, cx: &mut App) {
    let said = failure_text(error, sync.client().base_url());
    window.push_notification(Notification::new().message(said), cx);
}
