//! Rows put in another order by carrying them: the rail's, the channel list's, and those of a
//! community's Layout.

use crate::theme::ActiveTokens as _;
use crate::{fonts, hold};
use gpui_kit::*;

/// A row that is dragged to a new place, by the mouse or by a finger held on it.
pub trait CarriedRow: StatefulInteractiveElement + Sized {
    /// Has the row dragged as `drag`, with `label`, as its handle would say it, following the
    /// pointer. A finger that moves before the press takes scrolls the list, and the press is felt
    /// in the hand.
    fn carried_as<T: 'static>(self, drag: T, label: SharedString) -> Self {
        self.on_drag(drag, move |_, _, window, cx| {
            if window.is_long_press_dragging() {
                hold::feel_press(cx);
            }
            let label = label.clone();
            cx.new(|_| DragGhost { label })
        })
        .drag_on_long_press()
    }
}

impl<E: StatefulInteractiveElement> CarriedRow for E {}

/// What follows the pointer while a row is dragged: its name.
struct DragGhost {
    label: SharedString,
}

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        div()
            // Drawn outside gpui-kit's root, which sets the font of everything else. A browser has
            // no system font to draw it in without one.
            .font_family(fonts::text(cx).family)
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface_raised)
            .text_color(tokens.ink)
            .text_sm()
            .shadow_md()
            .child(self.label.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::CarriedRow as _;
    use crate::hold::testing::felt;
    use crate::theme::{self, Choices};
    use gpui_kit::{
        Context, InputEvent as _, InteractiveElement as _, IntoElement, Modifiers, MouseButton,
        Render, Styled as _, TestAppContext, TouchEvent, TouchId, TouchPhase, Window,
        WindowAppearance, div, point, px,
    };
    use std::time::Duration;

    struct Row;

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("row")
                .size_full()
                .carried_as((), "Drag general".into())
        }
    }

    #[gpui_kit::test]
    fn a_row_is_felt_as_a_finger_picks_it_up_and_not_by_the_mouse(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::apply(Choices::default(), WindowAppearance::Light, cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| Row);
        let at = point(px(20.), px(20.));
        let before = felt();

        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        let moved = point(px(20.), px(60.));
        cx.simulate_mouse_move(moved, MouseButton::Left, Modifiers::default());
        assert!(cx.update(|_, cx| cx.has_active_drag()));
        cx.simulate_mouse_up(moved, MouseButton::Left, Modifiers::default());
        assert_eq!(felt(), before);

        let mut touch = |phase| {
            cx.update(|window, cx| {
                let touch = TouchEvent {
                    id: TouchId(1),
                    phase,
                    position: at,
                    predicted_position: None,
                    force: None,
                };
                window.dispatch_event(touch.to_platform_input(), cx);
            });
            cx.executor().advance_clock(Duration::from_millis(600));
            cx.run_until_parked();
            cx.update(|_, cx| cx.has_active_drag())
        };
        assert!(touch(TouchPhase::Started));
        assert_eq!(felt(), before + 1);
        assert!(!touch(TouchPhase::Ended));
    }
}
