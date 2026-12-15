//! Pages the app shows inside itself: a provider's player in a video card, and a plugin's view
//! of a channel. Each is a [`BrowserView`], which puts the page in the shell of
//! `aspen_embed_shell`, framed as the TypeScript client frames it.
//!
//! On the desktop the page is drawn by the browser helper (`helper`, `view`). Where there is no
//! helper (the web build, phones until their system web view hosts the shell), a view says the
//! page cannot be shown here and offers the system's browser. Whatever hosts a view, it is
//! driven the same way: [`EmbedEvent`]s from the page, and [`BrowserView::post`] and
//! [`BrowserView::set_context`] to it, so a plugin channel's bridge works on any host.

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
mod helper;
#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
mod keys;
#[cfg(any(target_family = "wasm", target_os = "android", target_os = "ios"))]
mod unavailable;
#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
mod view;

pub use aspen_embed_shell::Page;

/// The log target the browser helper's own lines, and its end, are logged under, which the
/// desktop app's log file names as their source.
pub const LOG_TARGET: &str = "browser";
#[cfg(any(target_family = "wasm", target_os = "android", target_os = "ios"))]
pub use unavailable::BrowserView;
#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
pub use view::BrowserView;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::*;

/// One page's port in a [`BrowserView`]: the page loaded again has another, and what was asked
/// over one is answered over it alone ([`BrowserView::reply`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Port(u64);

/// What a page in a [`BrowserView`] tells the app.
#[derive(Debug, Clone, PartialEq)]
pub enum EmbedEvent {
    /// A plugin's view posted `message` over `port` (`spec/plugins.md`, Views), as it posted it,
    /// for the app to check.
    Message {
        port: Port,
        message: serde_json::Value,
    },
    /// A plugin's view went to another page, so its port is closed and it can no longer act for
    /// the person; the view offers to load it again.
    Left,
}

/// A view of a provider's player at `src`, named `title` for assistive technology, which offers
/// to open `outside` (the video's own page) in the system's browser when it cannot be shown.
pub fn player(
    src: String,
    title: String,
    outside: Option<String>,
    cx: &mut App,
) -> Entity<BrowserView> {
    cx.new(|cx| BrowserView::new(Page::Player { src, title }, outside, None, None, cx))
}

/// Whether the page may have `url` opened in the system's browser: an `http` or `https` address,
/// read whole.
pub fn opens_outside(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

type Run = dyn Fn(&mut Window, &mut App);

/// The button a [`notice`] offers.
pub(crate) struct NoticeAction {
    label: String,
    run: Box<Run>,
}

impl NoticeAction {
    pub(crate) fn new(
        label: String,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> NoticeAction {
        NoticeAction {
            label,
            run: Box::new(run),
        }
    }
}

/// What a view shows in place of its page: `text`, and a button doing `action` when there is one.
pub(crate) fn notice(text: String, action: Option<NoticeAction>, cx: &App) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_3()
        .p_4()
        .bg(cx.theme().muted)
        .text_color(cx.theme().foreground)
        .child(div().max_w(rems(32.)).text_center().child(text))
        .children(action.map(|action| {
            Button::new("embed-action")
                .primary()
                .label(action.label)
                .on_click(move |_, window, cx| (action.run)(window, cx))
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::opens_outside;

    #[test]
    fn only_web_addresses_are_opened_outside() {
        assert!(opens_outside("https://www.youtube.com/watch?v=x"));
        assert!(opens_outside("http://127.0.0.1:18940/"));
        assert!(!opens_outside("javascript:alert(1)"));
        assert!(!opens_outside("file:///etc/passwd"));
        assert!(!opens_outside("aspen://open"));
        assert!(!opens_outside("not an address"));
    }
}
