//! A view where this build has no browser to draw the page with: it says the page cannot be
//! shown here and offers the system's browser.

use super::{EmbedEvent, NoticeAction, Page, Port, notice};
use aspen_client_core::i18n::tr;
use gpui_kit::*;

pub struct BrowserView {
    outside: Option<String>,
}

impl EventEmitter<EmbedEvent> for BrowserView {}

impl BrowserView {
    pub fn new(
        _page: Page,
        outside: Option<String>,
        _left: Option<SharedString>,
        _context: Option<serde_json::Value>,
        _cx: &mut Context<Self>,
    ) -> BrowserView {
        BrowserView { outside }
    }

    pub fn post(&self, _message: &serde_json::Value) {}

    pub fn reply(&self, _port: Port, _message: &serde_json::Value) {}

    pub fn set_context(&mut self, _context: serde_json::Value) {}
}

impl Render for BrowserView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let outside = self.outside.clone();
        notice(
            tr::embed::unavailable(),
            outside.map(|outside| {
                NoticeAction::new(tr::embed::open_in_browser(), move |_, cx| {
                    cx.open_url(&outside)
                })
            }),
            cx,
        )
    }
}
