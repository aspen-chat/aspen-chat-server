//! Aspen fork: what keeps the presses outside an open popup from reaching what is beneath it.

use crate::POPUP_PRIORITY;
use gpui::{
    App, Global, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Styled as _,
    Window, WindowId, anchored, deferred, div, point, px,
};
use std::collections::HashMap;

/// How far down each window its shields start.
#[derive(Default)]
struct ShieldTops(HashMap<WindowId, Pixels>);

impl Global for ShieldTops {}

/// Has `window`'s shields start `top` down it: beneath the title bar its application draws, which
/// stays within reach while a popup is open, as one the system draws does.
pub fn set_shield_top(window: &Window, top: Pixels, cx: &mut App) {
    let id = window.window_handle().window_id();
    let tops = &mut cx.default_global::<ShieldTops>().0;
    if top > px(0.) {
        tops.insert(id, top);
    } else {
        tops.remove(&id);
    }
}

/// A layer over the whole window, its title bar apart, for what opens a popup over the page to
/// draw right before that popup's own layer, at the same priority ([`POPUP_PRIORITY`]).
///
/// While a popup is open, a press outside it closes it and does nothing else, nothing beneath it
/// scrolls or is hovered, and a web page beneath is told of none of it. The popup's own trigger is
/// beneath it too, so a press on it closes the popup rather than opening it again. A press of the
/// right button alone goes through, to open at once the menu of what it lands on.
pub fn shield(window: &Window, cx: &App) -> impl IntoElement + use<> {
    let top = cx
        .try_global::<ShieldTops>()
        .and_then(|tops| tops.0.get(&window.window_handle().window_id()).copied())
        .unwrap_or_default();
    let size = window.viewport_size();
    deferred(
        anchored().position(point(px(0.), top)).child(
            div()
                .occlude_except_secondary_press()
                .w(size.width)
                .h((size.height - top).max(px(0.))),
        ),
    )
    .with_priority(POPUP_PRIORITY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Popover;
    use gpui::{
        Context, Modifiers, MouseButton, Render, ScrollDelta, ScrollWheelEvent,
        StatefulInteractiveElement as _, TestAppContext, VisualTestContext,
    };
    use std::{cell::RefCell, rc::Rc};

    type Heard = Rc<RefCell<Vec<&'static str>>>;

    /// A page that says what reaches it, with a popover over it.
    struct Page {
        heard: Heard,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let hear = |what: &'static str| {
                let heard = self.heard.clone();
                move || heard.borrow_mut().push(what)
            };
            let (down, click, right, wheel, hover) = (
                hear("press"),
                hear("click"),
                hear("right press"),
                hear("wheel"),
                hear("hover"),
            );
            div()
                .id("page")
                .size_full()
                .on_mouse_down(MouseButton::Left, move |_, _, _| down())
                .on_click(move |_, _, _| click())
                .on_mouse_down(MouseButton::Right, move |_, _, _| right())
                .on_scroll_wheel(move |_, _, _| wheel())
                .on_hover(move |over, _, _| {
                    if *over {
                        hover()
                    }
                })
                .child(
                    Popover::new("popover")
                        .trigger_with(|_, _, _| div().size(px(40.)).into_any_element())
                        .content(|_, _, _| div().debug_selector(|| "content".into()).size(px(40.))),
                )
        }
    }

    const TRIGGER: gpui::Point<Pixels> = point(px(20.), px(20.));
    const BESIDE: gpui::Point<Pixels> = point(px(300.), px(300.));

    fn open(cx: &mut TestAppContext) -> (&mut VisualTestContext, Heard) {
        cx.update(crate::init);
        let heard = Heard::default();
        let (_, cx) = cx.add_window_view({
            let heard = heard.clone();
            move |_, _| Page { heard }
        });
        draw(cx);
        press(cx, TRIGGER, MouseButton::Left);
        assert!(shown(cx), "a press on its trigger opens the popover");
        heard.borrow_mut().clear();
        (cx, heard)
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    /// A press and its release, the window drawn between them as it is between a person's.
    fn press(cx: &mut VisualTestContext, at: gpui::Point<Pixels>, button: MouseButton) {
        cx.simulate_mouse_down(at, button, Modifiers::default());
        draw(cx);
        cx.simulate_mouse_up(at, button, Modifiers::default());
        draw(cx);
    }

    /// What the page heard but the pointer's coming over it, as it does once nothing covers it.
    fn pressed(heard: &Heard) -> Vec<&'static str> {
        let heard = heard.borrow();
        heard
            .iter()
            .copied()
            .filter(|what| *what != "hover")
            .collect()
    }

    fn shown(cx: &mut VisualTestContext) -> bool {
        cx.debug_bounds("content").is_some()
    }

    #[gpui::test]
    fn a_press_beside_a_popover_only_closes_it(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        press(cx, BESIDE, MouseButton::Left);
        assert!(!shown(cx));
        assert!(pressed(&heard).is_empty(), "the page heard {heard:?}");

        press(cx, BESIDE, MouseButton::Left);
        assert_eq!(pressed(&heard), ["press", "click"], "with nothing over it");
    }

    #[gpui::test]
    fn a_press_on_its_trigger_closes_a_popover_for_good(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        press(cx, TRIGGER, MouseButton::Left);
        assert!(!shown(cx));
        assert!(pressed(&heard).is_empty(), "the page heard {heard:?}");

        press(cx, TRIGGER, MouseButton::Left);
        assert!(shown(cx), "the next press opens it");
    }

    #[gpui::test]
    fn nothing_beneath_a_popover_scrolls_or_is_hovered(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        cx.simulate_mouse_move(BESIDE, None, Modifiers::default());
        cx.simulate_event(ScrollWheelEvent {
            position: BESIDE,
            delta: ScrollDelta::Pixels(point(px(0.), px(-20.))),
            ..Default::default()
        });
        draw(cx);
        assert!(shown(cx), "neither closes it");
        assert!(heard.borrow().is_empty(), "the page heard {heard:?}");
    }

    #[gpui::test]
    fn a_right_press_beside_a_popover_goes_on_to_what_is_beneath(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        press(cx, BESIDE, MouseButton::Right);
        assert!(!shown(cx));
        assert_eq!(pressed(&heard), ["right press"]);
    }

    #[gpui::test]
    fn the_title_bar_stays_within_reach(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        cx.update(|window, cx| {
            set_shield_top(window, px(80.), cx);
            window.refresh();
        });
        draw(cx);
        press(cx, point(px(300.), px(60.)), MouseButton::Left);
        assert!(!shown(cx));
        assert_eq!(pressed(&heard), ["press", "click"]);
    }
}
