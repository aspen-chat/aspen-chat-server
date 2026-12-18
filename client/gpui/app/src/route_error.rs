//! What shows in a screen's place when there is nothing there (`NotFound.tsx`) or it cannot be
//! shown (`RouteError.tsx`): why, in the middle, as the page's title, and the ways on from it.

use crate::theme::ActiveTokens as _;
use crate::{contained::Kept, spoken};
use aspen_client_core::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{StyledExt as _, v_flex};
use gpui_kit::*;

/// What a button does.
pub type Act = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

/// Where there is nothing to show: the way home.
pub fn not_found(home: Act, cx: &App) -> AnyElement {
    screen(tr::not_found_heading(), None, home, cx)
}

/// What could not be shown: a way to try again, and the way home.
pub fn route_error(retry: Act, home: Act, cx: &App) -> AnyElement {
    screen(tr::route_error_heading(), Some(retry), home, cx)
}

fn screen(text: String, retry: Option<Act>, home: Act, cx: &App) -> AnyElement {
    v_flex()
        .id("route-error")
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap_3()
        .p_6()
        .text_color(cx.tokens().ink)
        .child(
            spoken::heading("route-error-heading", 1, text)
                .text_center()
                .text_xl()
                .font_semibold()
                .test_support(),
        )
        .children(retry.map(|retry| {
            Button::new("retry")
                .outline()
                .label(tr::retry())
                .on_click(move |_, window, cx| retry(window, cx))
        }))
        .child(
            Button::new("back-home")
                .link()
                .label(tr::back_home())
                .on_click(move |_, window, cx| home(window, cx)),
        )
        .into_any_element()
}

/// Draws the screen kept in `view` again: a [`route_error`]'s retry.
pub fn again<V: 'static, P: PartialEq + 'static>(view: WeakEntity<V>, kept: Kept<V, P>) -> Act {
    std::rc::Rc::new(move |_, cx| {
        let _ = view.update(cx, |view, cx| {
            (kept.of)(view).retry();
            cx.notify();
        });
    })
}
