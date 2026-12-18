//! A view where this build has no browser to draw the page with: it says the page cannot be
//! shown here, and offers the system's browser when the page has an address there.

use super::{EmbedEvent, Face, Page, Port};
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

    pub fn set_faces(&mut self, _faces: Vec<Face>) {}
}

impl Render for BrowserView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        super::unavailable(self.outside.clone(), cx)
    }
}

/// No page is shown here, so none is full screen.
pub fn full_screen_shown(_: &Window, _: &App) -> bool {
    false
}

/// No page is shown here, so none is drawn over the window.
pub fn full_screen_layer(_: &Window, _: &App) -> Option<AnyElement> {
    None
}
