//! The pages the app shows in place of its screen, signed in or out: the Open Source Attributions
//! and the deployment's Privacy Policy and Terms of Use (`/attributions`, `/privacy`, and
//! `/terms` in the TypeScript client). Whatever opens one (About Aspen over Settings, the
//! sign-in screen's foot) closes the dialogs over it first, as following one of those links does
//! there.

use aspen_client_api::DocumentKind;
use aspen_client_core::net::Client;
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use std::rc::Rc;

/// A page shown in place of the screen.
#[derive(Clone)]
pub enum Page {
    Attributions,
    /// One of the documents of `client`'s deployment: the home deployment's signed in, and the
    /// one the sign-in screen names signed out.
    Document {
        kind: DocumentKind,
        client: Client,
    },
}

/// Shows a page in place of the screen.
type Open = dyn Fn(Page, &mut Window, &mut App);

/// The window's root's [`Open`].
struct Opener(Rc<Open>);

impl Global for Opener {}

/// Has `open` show each page asked for; called once, by the window's root.
pub fn serve(open: impl Fn(Page, &mut Window, &mut App) + 'static, cx: &mut App) {
    cx.set_global(Opener(Rc::new(open)));
}

/// Closes the dialogs over the screen and shows `page` in its place.
pub fn open(page: Page, window: &mut Window, cx: &mut App) {
    window.close_all_dialogs(cx);
    let Some(opener) = cx.try_global::<Opener>().map(|opener| opener.0.clone()) else {
        log::warn!("no window shows pages");
        return;
    };
    opener(page, window, cx);
}

/// [`open`], once the window's root is free to show it: for a page a view the root is updating
/// opens, as the links the root holds are opened.
pub fn open_soon(page: Page, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| open(page, window, cx));
}
