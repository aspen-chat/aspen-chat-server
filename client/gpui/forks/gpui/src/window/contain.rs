//! Aspen fork: an element whose failure to draw stays within it ([`contained`]).

use super::{DrawPhase, ElementScale, PrepaintStateIndex, Window, a11y::A11yCheckpoint};
use crate::{
    AnyElement, App, AvailableSpace, Bounds, DispatchNodeId, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels,
};
use std::{
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

/// Aspen fork: draws `element` so that a panic while it is rendered, laid out, prepainted, or
/// painted, or while something it defers is drawn, takes nothing else of the window down.
///
/// When one panics, `fallback`'s element stands in its place within its bounds, in the same frame
/// but for a panic in paint, which leaves what was painted until the next. `failed` is then called
/// once the window's update ends: it is for the caller to remember the failure, draw something
/// else from the next frame on, and decide when to try again. Without unwinding (`panic = "abort"`,
/// WebAssembly) a panic ends the program as everywhere.
pub fn contained(
    element: impl IntoElement,
    fallback: impl FnOnce(&mut Window, &mut App) -> AnyElement + 'static,
    failed: impl Fn(&mut App) + 'static,
) -> Contained {
    Contained {
        element: Some(element.into_any_element()),
        fallback: Some(Box::new(fallback)),
        boundary: DrawBoundary(Rc::new(Boundary {
            failed: Cell::new(false),
            on_failed: Rc::new(failed),
        })),
    }
}

/// What [`contained`] returns.
pub struct Contained {
    element: Option<AnyElement>,
    fallback: Option<Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>>,
    boundary: DrawBoundary,
}

impl Contained {
    /// The fallback, its size asked for in the element's place.
    fn fall_back(&mut self, window: &mut Window, cx: &mut App) -> Option<LayoutId> {
        let mut fallback = (self.fallback.take()?)(window, cx);
        let layout = fallback.request_layout(window, cx);
        self.element = Some(fallback);
        Some(layout)
    }
}

impl Element for Contained {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let boundary = self.boundary.clone();
        let mut element = self.element.take();
        let layout = window.contain(&boundary, cx, |window, cx| {
            element
                .as_mut()
                .map(|element| element.request_layout(window, cx))
        });
        let layout = if let Some(Some(layout)) = layout {
            self.element = element;
            Some(layout)
        } else {
            self.fall_back(window, cx)
        };
        let layout = layout.unwrap_or_else(|| window.request_layout(Default::default(), None, cx));
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let boundary = self.boundary.clone();
        let Some(mut element) = self.element.take() else {
            return;
        };
        // Something within failed as it was measured, after its layout was asked for.
        let measured = self.fallback.is_none() || !boundary.has_failed();
        if measured
            && window
                .contain(&boundary, cx, |window, cx| element.prepaint(window, cx))
                .is_some()
        {
            self.element = Some(element);
        } else if let Some(layout) = self.fall_back(window, cx)
            && let Some(fallback) = self.element.as_mut()
        {
            let scale_factor = window.scale_factor();
            if let Some(engine) = window.layout_engine.as_mut() {
                engine.stretch_auto_size_to_fill(layout, bounds.size, scale_factor);
            }
            fallback.prepaint_as_root(
                bounds.origin,
                bounds.size.map(AvailableSpace::Definite),
                window,
                cx,
            );
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let boundary = self.boundary.clone();
        if let Some(element) = self.element.as_mut() {
            window.contain(&boundary, cx, |window, cx| element.paint(window, cx));
        }
    }
}

struct Boundary {
    failed: Cell<bool>,
    on_failed: Rc<dyn Fn(&mut App)>,
}

/// The [`contained`] element something is drawn within, told when it fails to draw. What a window
/// draws apart from the element (a deferred draw, a size measured as the window is laid out) keeps
/// the one it belongs to.
#[derive(Clone)]
pub(super) struct DrawBoundary(Rc<Boundary>);

impl DrawBoundary {
    fn has_failed(&self) -> bool {
        self.0.failed.get()
    }
}

/// Where a window's drawing stood before it drew something that may fail.
struct Standing {
    element_ids: usize,
    text_styles: usize,
    text_scales: usize,
    rem_sizes: usize,
    rendered_entities: usize,
    element_offsets: usize,
    content_masks: usize,
    image_caches: usize,
    boundaries: usize,
    access_scopes: usize,
    element_opacity: f32,
    element_scale: ElementScale,
    refreshing: bool,
    active_node: Option<DispatchNodeId>,
    phase: StandingPhase,
}

enum StandingPhase {
    /// What was prepainted since is taken back.
    Prepaint {
        index: PrepaintStateIndex,
        a11y: Option<A11yCheckpoint>,
    },
    /// What was painted since is left, its layers, tab groups, and holds on tab stops closed.
    Paint {
        layers: usize,
        tab_groups: usize,
        tab_holds: usize,
    },
}

impl Window {
    /// The [`contained`] element being drawn, if any.
    pub(super) fn draw_boundary(&self) -> Option<DrawBoundary> {
        self.draw_boundaries.last().cloned()
    }

    /// `draw`'s result, contained where there is a `boundary` ([`Window::contain`]).
    pub(super) fn contain_within<R>(
        &mut self,
        boundary: Option<&DrawBoundary>,
        cx: &mut App,
        draw: impl FnOnce(&mut Self, &mut App) -> R,
    ) -> Option<R> {
        match boundary {
            Some(boundary) => self.contain(boundary, cx, draw),
            None => Some(draw(self, cx)),
        }
    }

    /// `draw`'s result, or `None` when it panicked: the window is then as it was, ready to draw
    /// what comes next, and `boundary` is told.
    fn contain<R>(
        &mut self,
        boundary: &DrawBoundary,
        cx: &mut App,
        draw: impl FnOnce(&mut Self, &mut App) -> R,
    ) -> Option<R> {
        self.draw_boundaries.push(boundary.clone());
        let drawn = self.attempt(cx, draw);
        self.draw_boundaries.pop();
        if drawn.is_none() && !boundary.0.failed.replace(true) {
            let failed = boundary.0.on_failed.clone();
            cx.defer(move |cx| failed(cx));
        }
        drawn
    }

    /// Aspen fork: `build`'s result, or `None` when it panicked: the window is then as it was,
    /// ready to draw what comes next. It is for what runs while the window draws and makes an
    /// element, rather than being one that [`contained`] could hold, and does not outlast a
    /// program that cannot unwind, as [`contained`] says.
    pub fn attempt<R>(
        &mut self,
        cx: &mut App,
        build: impl FnOnce(&mut Self, &mut App) -> R,
    ) -> Option<R> {
        let standing = self.standing(cx);
        // Unwinding leaves the window's stacks raised, which `stand_again` lowers, and the app's
        // own state whole (`App::update`).
        let built = catch_unwind(AssertUnwindSafe(|| build(self, cx))).ok();
        if built.is_none() {
            self.stand_again(standing, cx);
        }
        built
    }

    fn standing(&self, cx: &App) -> Standing {
        Standing {
            element_ids: self.element_id_stack.len(),
            text_styles: self.text_style_stack.len(),
            text_scales: self.text_scale_stack.len(),
            rem_sizes: self.rem_size_override_stack.len(),
            rendered_entities: self.rendered_entity_stack.len(),
            element_offsets: self.element_offset_stack.len(),
            content_masks: self.content_mask_stack.len(),
            image_caches: self.image_cache_stack.len(),
            boundaries: self.draw_boundaries.len(),
            access_scopes: cx.entities.access_depth(),
            element_opacity: self.element_opacity,
            element_scale: self.element_scale,
            refreshing: self.refreshing,
            active_node: self.next_frame.dispatch_tree.active_node_id(),
            phase: if self.invalidator.phase() == DrawPhase::Paint {
                StandingPhase::Paint {
                    layers: self.next_frame.scene.layer_depth(),
                    tab_groups: self.next_frame.tab_stops.group_depth(),
                    tab_holds: self.next_frame.tab_stops.hold_depth(),
                }
            } else {
                StandingPhase::Prepaint {
                    index: self.prepaint_index(),
                    a11y: self.a11y.is_active().then(|| self.a11y.checkpoint()),
                }
            },
        }
    }

    fn stand_again(&mut self, standing: Standing, cx: &mut App) {
        let Standing {
            element_ids,
            text_styles,
            text_scales,
            rem_sizes,
            rendered_entities,
            element_offsets,
            content_masks,
            image_caches,
            boundaries,
            access_scopes,
            element_opacity,
            element_scale,
            refreshing,
            active_node,
            phase,
        } = standing;
        while self.element_id_stack.len() > element_ids {
            self.element_id_stack.pop();
        }
        self.text_style_stack.truncate(text_styles);
        self.text_scale_stack.truncate(text_scales);
        self.rem_size_override_stack.truncate(rem_sizes);
        self.rendered_entity_stack.truncate(rendered_entities);
        self.element_offset_stack.truncate(element_offsets);
        self.content_mask_stack.truncate(content_masks);
        self.image_cache_stack.truncate(image_caches);
        self.draw_boundaries.truncate(boundaries);
        while cx.entities.access_depth() > access_scopes {
            cx.entities.pop_access_scope();
        }
        self.element_opacity = element_opacity;
        self.element_scale = element_scale;
        self.refreshing = refreshing;
        self.next_frame.dispatch_tree.reactivate(active_node);
        match phase {
            StandingPhase::Prepaint { index, a11y } => self.take_back_prepaint(index, a11y),
            StandingPhase::Paint {
                layers,
                tab_groups,
                tab_holds,
            } => {
                while self.next_frame.scene.layer_depth() > layers {
                    self.next_frame.scene.pop_layer();
                }
                while self.next_frame.tab_stops.group_depth() > tab_groups {
                    self.next_frame.tab_stops.end_group();
                }
                while self.next_frame.tab_stops.hold_depth() > tab_holds {
                    self.next_frame.tab_stops.end_hold();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::contained;
    use crate::{
        App, AppContext as _, BorrowAppContext as _, Bounds, Context, Element, ElementId, Entity,
        GlobalElementId, InspectorElementId, InteractiveElement as _, IntoElement, LayoutId,
        Modifiers, MouseButton, ParentElement as _, Pixels, Render, Role,
        StatefulInteractiveElement as _, Style, Styled as _, TestAppContext, VisualTestContext,
        Window, anchored, deferred, div, point, px, size,
    };
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum At {
        Nowhere,
        Render,
        Layout,
        Measure,
        Prepaint,
        Paint,
        DeferredPrepaint,
        DeferredPaint,
    }

    /// An element that panics at one step of drawing.
    struct Failing(At);

    impl Element for Failing {
        type RequestLayoutState = ();
        type PrepaintState = ();

        fn id(&self) -> Option<ElementId> {
            Some("failing".into())
        }

        fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
            None
        }

        fn request_layout(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            window: &mut Window,
            _: &mut App,
        ) -> (LayoutId, ()) {
            assert!(self.0 != At::Layout, "this layout fails");
            let fails = self.0 == At::Measure;
            let layout = window.request_measured_layout(Style::default(), move |_, _, _, _| {
                assert!(!fails, "this measure fails");
                size(px(10.), px(10.))
            });
            (layout, ())
        }

        fn prepaint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            _: Bounds<Pixels>,
            _: &mut (),
            _: &mut Window,
            _: &mut App,
        ) {
            assert!(
                !matches!(self.0, At::Prepaint | At::DeferredPrepaint),
                "this prepaint fails"
            );
        }

        fn paint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            _: Bounds<Pixels>,
            _: &mut (),
            _: &mut (),
            window: &mut Window,
            _: &mut App,
        ) {
            window.with_tab_group(Some(3), |window| {
                window.paint_layer(|_| {
                    assert!(
                        !matches!(self.0, At::Paint | At::DeferredPaint),
                        "this paint fails"
                    );
                });
            });
        }
    }

    /// A route that fails at `at`.
    struct Route {
        at: At,
    }

    impl Render for Route {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            assert!(self.at != At::Render, "this render fails");
            let failing = Failing(self.at);
            let within = div()
                .id("route")
                .role(Role::Group)
                .debug_selector(|| "route".into())
                .size_full()
                .overflow_scroll()
                .tab_stops_while_focused(&cx.focus_handle())
                .opacity(0.5)
                .text_color(crate::red())
                .key_context("Route");
            match self.at {
                At::DeferredPrepaint | At::DeferredPaint => {
                    within.child(deferred(anchored().child(failing)))
                }
                _ => within.child(failing),
            }
        }
    }

    struct Shell {
        route: Entity<Route>,
        failed: Rc<Cell<usize>>,
        /// Whether it draws the error by itself once the route has failed.
        remembers: bool,
        gave_up: bool,
        pressed: usize,
    }

    impl Render for Shell {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let error = || {
                div()
                    .id("error")
                    .role(Role::Group)
                    .debug_selector(|| "error".into())
                    .size_full()
                    .child("It failed")
            };
            let place = div().debug_selector(|| "place".into()).w(px(200.)).h_full();
            let place = if self.gave_up {
                place.child(error())
            } else {
                let shell = cx.entity().downgrade();
                let failed = self.failed.clone();
                place.child(contained(
                    self.route.clone(),
                    move |_, _| error().into_any_element(),
                    move |cx| {
                        failed.set(failed.get() + 1);
                        shell
                            .update(cx, |shell, cx| {
                                if shell.remembers {
                                    shell.gave_up = true;
                                    cx.notify();
                                }
                            })
                            .unwrap();
                    },
                ))
            };
            div().flex().size_full().child(place).child(
                div()
                    .id("beside")
                    .tab_index(0)
                    .role(Role::Button)
                    .aria_label("Beside")
                    .debug_selector(|| "beside".into())
                    .size(px(50.))
                    .on_click(cx.listener(|shell, _, _, _| shell.pressed += 1)),
            )
        }
    }

    /// Aspen fork: whatever step of drawing a contained element fails at, what stands beside it is
    /// drawn and works, the fallback takes its place, and drawn again once it is well it is whole.
    #[gpui::test]
    fn test_aspen_a_failure_to_draw_stays_in_its_element(cx: &mut TestAppContext) {
        for at in [
            At::Nowhere,
            At::Render,
            At::Layout,
            At::Measure,
            At::Prepaint,
            At::Paint,
            At::DeferredPrepaint,
            At::DeferredPaint,
        ] {
            let failed = Rc::new(Cell::new(0));
            let route = cx.new(|_| Route { at });
            let (shell, cx): (Entity<Shell>, &mut VisualTestContext) = cx.add_window_view({
                let (route, failed) = (route.clone(), failed.clone());
                |_, _| Shell {
                    route,
                    failed,
                    remembers: true,
                    gave_up: false,
                    pressed: 0,
                }
            });
            cx.simulate_accessibility_activation();
            cx.run_until_parked();

            let place = cx.debug_bounds("place").unwrap();
            let fails = at != At::Nowhere;
            assert_eq!(failed.get(), usize::from(fails), "{at:?}");
            assert_eq!(cx.debug_bounds("error"), fails.then_some(place), "{at:?}");
            assert_eq!(cx.debug_bounds("route").is_some(), !fails, "{at:?}");
            let beside = cx.debug_bounds("beside").unwrap();
            assert_eq!(beside.origin.x, px(200.), "{at:?}");
            cx.simulate_click(beside.center(), Modifiers::none());
            assert_eq!(shell.read_with(cx, |shell, _| shell.pressed), 1, "{at:?}");

            route.update(cx, |route, _| route.at = At::Nowhere);
            shell.update(cx, |shell, cx| {
                shell.gave_up = false;
                cx.notify();
            });
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("route"), Some(place), "{at:?}");
            assert_eq!(cx.debug_bounds("error"), None, "{at:?}");
            assert_eq!(failed.get(), usize::from(fails), "{at:?}");
            cx.update(|window, _| {
                assert!(window.element_id_stack.is_empty());
                assert!(window.text_style_stack.is_empty());
                assert!(window.content_mask_stack.is_empty());
                assert!(window.element_offset_stack.is_empty());
                assert!(window.rendered_entity_stack.is_empty());
                assert!(window.draw_boundaries.is_empty());
            });
        }
    }

    /// Aspen fork: in the frame the failure happens in, but for a failure to paint, the fallback
    /// already stands in the element's place.
    #[gpui::test]
    fn test_aspen_a_fallback_stands_in_the_same_frame(cx: &mut TestAppContext) {
        for at in [At::Render, At::Layout, At::Measure, At::Prepaint] {
            let route = cx.new(|_| Route { at });
            let (_, cx) = cx.add_window_view(|_, _| Shell {
                route,
                failed: Rc::default(),
                remembers: false,
                gave_up: false,
                pressed: 0,
            });
            let place = cx.debug_bounds("place").unwrap();
            assert_eq!(cx.debug_bounds("error"), Some(place), "{at:?}");
            assert_eq!(cx.debug_bounds("route"), None, "{at:?}");
        }
    }

    /// Aspen fork: Tab stops drawn after an element that failed as it was painted, holding its own
    /// back, are not held with them.
    #[gpui::test]
    fn test_aspen_a_failure_to_paint_ends_the_holds_on_tab_stops(cx: &mut TestAppContext) {
        let route = cx.new(|_| Route { at: At::Paint });
        let (_, cx) = cx.add_window_view(|_, _| Shell {
            route,
            failed: Rc::default(),
            remembers: false,
            gave_up: false,
            pressed: 0,
        });
        cx.update(|window, cx| {
            assert!(window.focused(cx).is_none());
            window.focus_next(cx);
            assert!(window.focused(cx).is_some());
        });
    }

    /// What is dragged and what its handle tells by the pointer, which fail to draw at `at`.
    struct Handle(At);

    impl Render for Handle {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let at = self.0;
            div()
                .size_full()
                .child(
                    div()
                        .id("handle")
                        .debug_selector(|| "handle".into())
                        .size(px(40.))
                        .on_drag((), move |_, _, _, cx| cx.new(|_| Route { at }))
                        .tooltip(move |_, cx| cx.new(|_| Route { at }).into()),
                )
                .child(div().debug_selector(|| "beside".into()).size(px(40.)))
        }
    }

    /// Aspen fork: what is dragged and a tooltip, which the window draws by themselves, fail to
    /// draw alone: the drag is let go of, and the window goes on.
    #[gpui::test]
    fn test_aspen_a_drag_and_a_tooltip_that_fail_to_draw_take_nothing_with_them(
        cx: &mut TestAppContext,
    ) {
        for at in [
            At::Nowhere,
            At::Render,
            At::Layout,
            At::Measure,
            At::Prepaint,
            At::Paint,
        ] {
            let (_, cx) = cx.add_window_view(|_, _| Handle(at));
            let fails = at != At::Nowhere;
            let handle = cx.debug_bounds("handle").unwrap().center();

            cx.simulate_mouse_move(handle, None, Modifiers::none());
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(2));
            cx.run_until_parked();
            assert_eq!(
                cx.debug_bounds("route").is_some(),
                !fails || at == At::Paint,
                "{at:?}: the tooltip"
            );
            assert!(cx.debug_bounds("beside").is_some(), "{at:?}");

            cx.simulate_mouse_down(handle, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_move(
                handle + point(px(15.), px(15.)),
                MouseButton::Left,
                Modifiers::none(),
            );
            cx.run_until_parked();
            assert_eq!(cx.update(|_, cx| cx.has_active_drag()), !fails, "{at:?}");
            assert!(cx.debug_bounds("beside").is_some(), "{at:?}");
            cx.simulate_mouse_up(handle, MouseButton::Left, Modifiers::none());
        }
    }

    /// Aspen fork: what is built on the way, rather than drawn as an element, fails alone too.
    #[gpui::test]
    fn test_aspen_an_attempt_that_panics_leaves_the_window_as_it_was(cx: &mut TestAppContext) {
        struct Building(Rc<Cell<Option<usize>>>);

        impl Render for Building {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let failed: Option<()> = window.attempt(cx, |window, _| {
                    window.text_style_stack.push(Default::default());
                    panic!("this build fails")
                });
                assert!(failed.is_none());
                self.0.set(window.attempt(cx, |_, _| 3));
                div().debug_selector(|| "built".into()).size_full()
            }
        }

        let built = Rc::new(Cell::new(None));
        let (_, cx) = cx.add_window_view({
            let built = built.clone();
            |_, _| Building(built)
        });
        assert_eq!(built.get(), Some(3));
        assert!(cx.debug_bounds("built").is_some());
        cx.update(|window, _| assert!(window.text_style_stack.is_empty()));
    }

    struct Counter(usize);

    impl crate::Global for Counter {}

    /// Aspen fork: an entity, a window, and a global whose update panics are still there, and the
    /// app goes on carrying out effects.
    #[gpui::test]
    fn test_aspen_an_update_that_panics_gives_back_what_it_took(cx: &mut TestAppContext) {
        let counter = cx.new(|_| Counter(0));
        let seen = Rc::new(Cell::new(0));
        let window = cx
            .add_empty_window()
            .update(|window, _| window.window_handle());
        cx.update(|cx| {
            cx.set_global(Counter(0));
            let seen = seen.clone();
            cx.observe(&counter, move |_, _| seen.set(seen.get() + 1))
                .detach();
        });

        let panicked = |update: &mut dyn FnMut()| {
            assert!(catch_unwind(AssertUnwindSafe(update)).is_err());
        };
        panicked(&mut || counter.update(cx, |_, _| panic!("this update fails")));
        panicked(&mut || {
            cx.update(|cx| {
                cx.update_global::<Counter, _>(|counter, _| {
                    counter.0 = 3;
                    panic!("this update fails")
                })
            })
        });
        panicked(&mut || {
            cx.update_window(window, |_, _, _| panic!("this update fails"))
                .unwrap()
        });

        counter.update(cx, |counter, cx| {
            counter.0 += 1;
            cx.notify();
        });
        assert_eq!(seen.get(), 1, "effects are carried out after a panic");
        assert_eq!(counter.read_with(cx, |counter, _| counter.0), 1);
        cx.update(|cx| assert_eq!(cx.global::<Counter>().0, 3));
        cx.update_window(window, |_, window, _| window.refresh())
            .expect("the window is still there");
    }
}
