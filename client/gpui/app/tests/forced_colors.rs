//! What the `gpui` fork draws under forced colours (`App::set_forced_highlight`).

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    BoxShadow, Context, FocusHandle, Hsla, InteractiveElement as _, IntoElement, Modifiers,
    MouseButton, ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _,
    TestAppContext, Toggled, VisualTestContext, Window, blue, div, point, px, red,
};

/// Things selected, pressed, and focused, and one that is neither, each ten pixels tall and under
/// the one before; then one with a blurred shadow and one whose shadow is a ring.
struct Page {
    focus: FocusHandle,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let row = |id: &'static str| div().id(id).w(px(40.)).h(px(10.));
        let shadow = |blur: f32| vec![BoxShadow::new(px(0.), px(0.), red()).blur_radius(px(blur))];
        div()
            .size_full()
            .child(row("selected").aria_selected(true))
            .child(row("not selected").aria_selected(false))
            .child(
                row("pressed")
                    .role(Role::Button)
                    .aria_toggled(Toggled::True),
            )
            .child(
                row("ticked")
                    .role(Role::CheckBox)
                    .aria_toggled(Toggled::True),
            )
            .child(row("focused").track_focus(&self.focus))
            .child(row("lifted").shadow(shadow(4.)))
            .child(row("ringed").shadow(shadow(0.)))
    }
}

/// Each outline drawn in `highlight`, by where its top is and how tall it is, and how many shadows
/// there are.
fn drawn(highlight: Hsla, cx: &mut VisualTestContext) -> (Vec<(f32, f32)>, usize) {
    cx.update(|window, cx| {
        window.render_frame(cx);
        let scale = window.scale_factor();
        let mut outlines: Vec<_> = window
            .painted_quads()
            .iter()
            .filter(|quad| quad.border_color == highlight)
            .map(|quad| {
                let (top, height) = (quad.bounds.origin.y, quad.bounds.size.height);
                (top.as_f32() / scale, height.as_f32() / scale)
            })
            .collect();
        // An outline is drawn an edge at a time.
        outlines.dedup();
        (outlines, window.painted_shadows().len())
    })
}

#[gpui_kit::test]
fn what_is_chosen_and_focused_is_outlined(cx: &mut TestAppContext) {
    let highlight = blue();
    let (page, cx) = cx.add_window_view(|_, cx| Page {
        focus: cx.focus_handle().tab_stop(true),
    });
    let focus = page.read_with(cx, |page, _| page.focus.clone());
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.simulate_keystrokes("a");
    assert_eq!(
        drawn(highlight, cx),
        (vec![], 2),
        "in the application's own colours"
    );

    cx.update(|_, cx| cx.set_forced_highlight(Some(highlight)));
    let (selected, pressed, focused) = ((0., 10.), (20., 10.), (36., 18.));
    assert_eq!(drawn(highlight, cx), (vec![selected, pressed, focused], 1));

    // The focus a press gives shows on nothing but what is typed into.
    cx.simulate_mouse_down(
        point(px(200.), px(200.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.update(|window, cx| window.focus(&focus, cx));
    assert_eq!(drawn(highlight, cx), (vec![selected, pressed], 1));
}
