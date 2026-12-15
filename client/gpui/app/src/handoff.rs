//! What a passkey ceremony or an identity provider's sign-in is handed to (`core::net`'s
//! `run_passkey_handoff` and `run_provider_handoff`): the system browser, never a browser of the
//! app's own, and the loopback listener it returns to. A build with no loopback listener (the
//! web build, whose page is a browser already) offers neither.

use aspen_client_core::net::{Loopback, OpenBrowser};
use aspen_client_io::Io;
use gpui_kit::{App, AsyncApp, Global};
use std::rc::Rc;

/// Where pages are opened instead of the system browser, which a driver sets to follow a
/// hand-off itself.
pub struct BrowserStandIn(pub Rc<dyn Fn(&str)>);

impl Global for BrowserStandIn {}

/// What the browser returns to on this build; `None` where there is none.
pub fn loopback(io: &Io) -> Option<&dyn Loopback> {
    #[cfg(not(target_family = "wasm"))]
    return Some(io);
    #[cfg(target_family = "wasm")]
    {
        let _ = io;
        None
    }
}

/// Opens a page in the system browser, or where a driver stands in for it.
pub fn browser(cx: &App) -> OpenBrowser {
    let app: AsyncApp = cx.to_async();
    Rc::new(move |page: &str| {
        app.update(|cx| match cx.try_global::<BrowserStandIn>() {
            Some(BrowserStandIn(open)) => open.clone()(page),
            None => cx.open_url(page),
        })
    })
}
