//! A page made full screen by its own button (a provider's player): the view drawn over the whole
//! window, dialogs and title bar included, with the window itself made full screen for as long as it
//! shows. The page's own way out leaves it, as do Escape, the page ending, and the view being
//! dropped (its message deleted, its channel left).

use super::BrowserView;
use gpui_kit::*;

/// Over everything else the window draws later than its tree: popups, dialogs, and toasts.
const PRIORITY: usize = usize::MAX;

/// The page full screen in `window`.
struct Shown {
    page: Entity<FullScreen>,
    window: AnyWindowHandle,
    /// Whether showing it made the window full screen. A window already full screen is left so.
    made_window_full: bool,
    _released: Subscription,
}

/// The one page full screen, if any.
#[derive(Default)]
struct Current(Option<Shown>);

impl Global for Current {}

/// Draws `view` in the window's layer, where the view's own place draws nothing.
struct FullScreen {
    view: WeakEntity<BrowserView>,
    _view: Subscription,
}

impl Render for FullScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .inset_0()
            .bg(black())
            .occlude()
            .children(self.view.update(cx, |view, cx| view.surface(cx)).ok())
    }
}

/// Shows `view` over the whole of `window`, and gives it the focus. While another page is full
/// screen, it goes back to its place instead.
pub(super) fn show(view: &WeakEntity<BrowserView>, window: &mut Window, cx: &mut App) {
    let Some(view) = view.upgrade() else {
        return;
    };
    if cx.default_global::<Current>().0.is_some() {
        view.update(cx, |view, cx| view.leave_full_screen(cx));
        return;
    }
    let released = window.observe_release(&view, cx, {
        let view = view.downgrade();
        move |_, window, cx| hide(&view, window, cx)
    });
    let page = cx.new(|cx| FullScreen {
        view: view.downgrade(),
        _view: cx.observe(&view, |_, _, cx| cx.notify()),
    });
    let made_window_full = !window.is_fullscreen();
    if made_window_full {
        window.toggle_fullscreen();
    }
    let focus = view.read(cx).focus_handle().clone();
    window.focus(&focus, cx);
    cx.set_global(Current(Some(Shown {
        page,
        window: window.window_handle(),
        made_window_full,
        _released: released,
    })));
    window.refresh();
}

/// Puts the window back as it was before `view` was shown over it, if it is.
pub(super) fn hide(view: &WeakEntity<BrowserView>, window: &mut Window, cx: &mut App) {
    let current = cx.default_global::<Current>();
    let Some(shown) = current.0.take() else {
        return;
    };
    if shown.page.read(cx).view != *view {
        cx.default_global::<Current>().0 = Some(shown);
        return;
    }
    if shown.made_window_full && window.is_fullscreen() {
        window.toggle_fullscreen();
    }
    window.refresh();
}

/// Leaves the page full screen in `window`, as Escape does; returns whether there was one.
pub(super) fn leave(window: &mut Window, cx: &mut App) -> bool {
    let Some(view) = in_window(window, cx).map(|page| page.read(cx).view.clone()) else {
        return false;
    };
    view.update(cx, |view, cx| view.leave_full_screen(cx))
        .is_ok()
}

/// The page full screen in `window`.
fn in_window(window: &Window, cx: &App) -> Option<Entity<FullScreen>> {
    let shown = cx.try_global::<Current>()?.0.as_ref()?;
    (shown.window == window.window_handle()).then(|| shown.page.clone())
}

/// Whether a page is full screen in `window`.
pub fn shown(window: &Window, cx: &App) -> bool {
    in_window(window, cx).is_some()
}

/// What the root of a window draws over everything else in it: the page full screen there.
pub fn layer(window: &Window, cx: &App) -> Option<AnyElement> {
    let page = in_window(window, cx)?;
    Some(deferred(page).with_priority(PRIORITY).into_any_element())
}
