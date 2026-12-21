//! The age gate's question and its refusal (`aspen_client_core::age_gate` decides which shows).
//! Each is a modal over a page with nothing behind it, which neither Escape nor a click outside
//! closes: the TypeScript client's `AgeGate`.

use aspen_client_core::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, StyledExt, h_flex, v_flex};
use gpui_kit::*;

/// The question "Are you 18 or older?", with No and Yes. `answer` is called with whether they
/// said yes. `focus` is the dialog's, which takes the keyboard as it opens so Tab reaches its
/// buttons.
pub fn question(
    focus: &FocusHandle,
    answer: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let no = answer.clone();
    modal(
        "age-question",
        tr::age_gate::question(),
        focus,
        Some(
            h_flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("age-no")
                        .outline()
                        .label(tr::age_gate::no())
                        .on_click(move |_, window, cx| no(false, window, cx)),
                )
                .child(
                    Button::new("age-yes")
                        .primary()
                        .label(tr::age_gate::yes())
                        .on_click(move |_, window, cx| answer(true, window, cx)),
                )
                .into_any_element(),
        ),
        cx,
    )
}

/// That the app is closed to its person, with nothing to press.
pub fn refusal(focus: &FocusHandle, cx: &App) -> AnyElement {
    modal("age-refusal", tr::age_gate::blocked(), focus, None, cx)
}

/// An alert dialog named by `heading`, centred over a dimmed, empty page.
fn modal(
    id: &'static str,
    heading: String,
    focus: &FocusHandle,
    actions: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .bg(black().opacity(0.4))
        .child(
            v_flex()
                .id(id)
                .test_support()
                .track_focus(focus)
                .role(Role::AlertDialog)
                .aria_label(heading.clone())
                .w_full()
                .max_w(rems(28.))
                .gap_4()
                .p_6()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .shadow_xl()
                .child(
                    crate::spoken::heading("age-heading", 1, heading)
                        .text_lg()
                        .font_semibold(),
                )
                .children(actions),
        )
        .into_any_element()
}
