//! Aspen fork: how every popover, menu, select list, and tooltip arrives, by one rule on the side
//! it opened on, and leaves, fading where it rests, as the TypeScript client's `[data-placement]`
//! rule moves them.

use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use std::time::Instant;
#[cfg(target_family = "wasm")]
use web_time::Instant;

use gpui::{
    Anchor, AnyElement, App, Bounds, Element, ElementId, Global, GlobalElementId, HitboxBehavior,
    InspectorElementId, IntoElement, LayoutId, Pixels, Point, Window, point, px,
};

use crate::{Placement, motion::Easing};

/// How a popup arrives: from `distance` off the side it opened on, fading in from nothing, over
/// `duration` along `easing`, at the reader's animation speed (`App::motion_scale`) and at once
/// where `App::reduce_motion` holds. Popups arrive only while the application has set it; without
/// it they appear in place, as upstream's do.
#[derive(Clone)]
pub struct PopupArrival {
    pub duration: Duration,
    /// Zero where the device reduces motion, which keeps the fade and drops the travel.
    pub distance: Pixels,
    pub easing: Easing,
}

impl Global for PopupArrival {}

/// Where a popup is drawn against its resting place, and how opaque, partway through arriving.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ArrivalPose {
    pub(crate) offset: Point<Pixels>,
    /// `None` once it has arrived.
    pub(crate) opacity: Option<f32>,
}

impl ArrivalPose {
    pub(crate) const REST: Self = Self {
        offset: Point {
            x: px(0.),
            y: px(0.),
        },
        opacity: None,
    };
}

/// The side of its anchor point that a corner-anchored popup lies on.
pub(crate) fn anchor_side(anchor: Anchor) -> Placement {
    match anchor {
        Anchor::TopLeft | Anchor::TopCenter | Anchor::TopRight => Placement::Bottom,
        Anchor::BottomLeft | Anchor::BottomCenter | Anchor::BottomRight => Placement::Top,
        Anchor::LeftCenter => Placement::Right,
        Anchor::RightCenter => Placement::Left,
    }
}

/// When the popup keyed by an element id was first drawn; dropped with the element state once a
/// frame is drawn without it, so a popup opened again arrives again.
struct ArrivalStart(Instant);

/// The pose of the popup keyed by `id`, on `side` of what opened it (below it where it has no
/// side), this frame, asking for the next frame while it is still arriving.
pub(crate) fn arrival_pose(
    id: &GlobalElementId,
    side: Option<Placement>,
    window: &mut Window,
    cx: &mut App,
) -> ArrivalPose {
    let Some(arrival) = cx.try_global::<PopupArrival>().cloned() else {
        return ArrivalPose::REST;
    };
    let now = cx.background_executor().now();
    let started = window.with_element_state::<ArrivalStart, _>(id, |state, _| {
        let started = state.map_or(now, |state| state.0);
        (started, ArrivalStart(started))
    });
    if cx.reduce_motion() || arrival.duration.is_zero() {
        return ArrivalPose::REST;
    }
    let elapsed = now
        .saturating_duration_since(started)
        .div_f32(cx.motion_scale());
    let progress = elapsed.as_secs_f32() / arrival.duration.as_secs_f32();
    if progress >= 1. {
        return ArrivalPose::REST;
    }
    window.request_animation_frame();
    let eased = arrival.easing.sample(progress).clamp(0., 1.);
    let travel = arrival.distance * (1. - eased);
    let offset = match side {
        Some(Placement::Bottom) | None => point(px(0.), -travel),
        Some(Placement::Top) => point(px(0.), travel),
        Some(Placement::Left) => point(travel, px(0.)),
        Some(Placement::Right) => point(-travel, px(0.)),
    };
    ArrivalPose {
        offset,
        opacity: Some(eased),
    }
}

/// How a popup leaves once it closes: fading out where it rests, over `duration` along `easing`,
/// at the reader's animation speed (`App::motion_scale`) and at once where `App::reduce_motion`
/// holds. Popups leave so only while the application sets it; without it they go the moment they
/// close, as upstream's do.
#[derive(Clone)]
pub struct PopupDeparture {
    pub duration: Duration,
    pub easing: Easing,
}

impl Global for PopupDeparture {}

/// A popup leaving, from the moment it closed. Its owner keeps drawing it, through
/// [`crate::Positioner::departs`] or [`Departing`], while [`Departure::leaving`] holds, and stops
/// drawing it afterwards. Drawn so, it takes no press: what it covers keeps the press from
/// reaching what lies beneath, as a closing dialog's surface does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Departure {
    since: Instant,
}

impl Departure {
    /// A popup closing now, or `None` where popups go at once: no [`PopupDeparture`] is set, it
    /// takes no time, or `App::reduce_motion` holds.
    pub fn start(cx: &App) -> Option<Self> {
        let departure = cx.try_global::<PopupDeparture>()?;
        if cx.reduce_motion() || departure.duration.is_zero() {
            return None;
        }
        Some(Self {
            since: cx.background_executor().now(),
        })
    }

    /// Whether the popup is still leaving, and so still drawn.
    pub fn leaving(&self, cx: &App) -> bool {
        self.opacity(cx).is_some()
    }

    /// How opaque the popup is drawn now; `None` once it has gone.
    pub(crate) fn opacity(&self, cx: &App) -> Option<f32> {
        let departure = cx.try_global::<PopupDeparture>()?;
        if cx.reduce_motion() || departure.duration.is_zero() {
            return None;
        }
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.since)
            .div_f32(cx.motion_scale());
        let progress = elapsed.as_secs_f32() / departure.duration.as_secs_f32();
        (progress < 1.).then(|| 1. - departure.easing.sample(progress).clamp(0., 1.))
    }
}

/// What a leaving popup draws this frame: its opacity, after asking for the next frame, or `None`
/// once it has gone. Then a shield over `bounds`, inserted after its content's hitboxes, takes
/// every press on it, so nothing inside answers one.
pub(crate) fn departing_opacity(
    departure: &Departure,
    window: &mut Window,
    cx: &App,
) -> Option<f32> {
    let opacity = departure.opacity(cx)?;
    window.request_animation_frame();
    Some(opacity)
}

/// Draws a popup positioned by something other than [`crate::Positioner`] leaving, as a
/// positioned popup leaves ([`crate::Positioner::departs`]): fading where it rests, taking no
/// press, and drawing nothing once it has gone.
pub struct Departing {
    departure: Departure,
    child: AnyElement,
}

impl Departing {
    pub fn new(departure: Departure, child: impl IntoElement) -> Self {
        Self {
            departure,
            child: child.into_any_element(),
        }
    }
}

impl Element for Departing {
    type RequestLayoutState = ();
    type PrepaintState = Option<f32>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let opacity = departing_opacity(&self.departure, window, cx)?;
        self.child.prepaint(window, cx);
        window.insert_hitbox(bounds, HitboxBehavior::BlockMouse);
        Some(opacity)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        opacity: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(opacity) = *opacity {
            window.with_element_opacity(Some(opacity), |window| self.child.paint(window, cx));
        }
    }
}

/// Draws a popup positioned by something other than [`crate::Positioner`] (GPUI's `anchored`, as
/// context menus and submenus are) arriving from `side`, keyed by `id`, as a positioned popup
/// arrives. Its layout keeps its resting place; what it draws, and where it takes the pointer,
/// travel with it.
pub struct Arriving {
    id: ElementId,
    side: Placement,
    child: AnyElement,
}

impl Arriving {
    pub fn new(id: impl Into<ElementId>, side: Placement, child: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            side,
            child: child.into_any_element(),
        }
    }

    /// Arriving from the side of its anchor point that `anchor` hangs it on.
    pub fn from_anchor(id: impl Into<ElementId>, anchor: Anchor, child: impl IntoElement) -> Self {
        Self::new(id, anchor_side(anchor), child)
    }
}

impl Element for Arriving {
    type RequestLayoutState = ();
    type PrepaintState = Option<f32>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let pose = match id {
            Some(id) => arrival_pose(id, Some(self.side), window, cx),
            None => ArrivalPose::REST,
        };
        window.with_element_offset(pose.offset, |window| self.child.prepaint(window, cx));
        pose.opacity
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        opacity: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_element_opacity(*opacity, |window| self.child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Positioner;
    use gpui::{
        Context, InteractiveElement as _, ParentElement as _, Render, Styled as _, TestAppContext,
        VisualTestContext, div, size,
    };

    const DURATION: Duration = Duration::from_millis(160);

    struct Host {
        placement: Placement,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let trigger = Bounds::new(point(px(200.), px(200.)), size(px(40.), px(20.)));
            div().size_full().child(
                Positioner::side(trigger)
                    .placement(self.placement)
                    .arrives("arrival")
                    .child(div().debug_selector(|| "probe".into()).size(px(30.))),
            )
        }
    }

    fn window(cx: &mut TestAppContext, placement: Placement) -> &mut VisualTestContext {
        cx.update(|cx| {
            crate::init(cx);
            cx.set_reduce_motion(false);
            cx.set_global(PopupArrival {
                duration: DURATION,
                distance: px(4.),
                easing: Easing::Linear,
            });
        });
        let (_, cx) = cx.add_window_view(move |_, _| Host { placement });
        cx.simulate_resize(size(px(600.), px(600.)));
        cx
    }

    fn probe(cx: &mut VisualTestContext) -> Point<Pixels> {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.debug_bounds("probe").expect("the popup is drawn").origin
    }

    /// Aspen fork: a popup comes the arrival's distance from the side it opened on, and rests
    /// once its duration has passed.
    #[gpui::test]
    fn a_popup_arrives_from_the_side_it_opened_on(cx: &mut TestAppContext) {
        for (placement, from) in [
            (Placement::Bottom, point(px(0.), px(-4.))),
            (Placement::Top, point(px(0.), px(4.))),
            (Placement::Left, point(px(4.), px(0.))),
            (Placement::Right, point(px(-4.), px(0.))),
        ] {
            let cx = window(cx, placement);
            let start = probe(cx);
            cx.executor().advance_clock(DURATION / 2);
            let midway = probe(cx);
            cx.executor().advance_clock(DURATION);
            let rest = probe(cx);
            assert_eq!(start - rest, from, "{placement:?} started off its side");
            assert_eq!(
                midway - rest,
                from / 2.,
                "{placement:?} was halfway at half its time"
            );
        }
    }

    /// Aspen fork: with GPUI's reduce-motion flag set, a popup is drawn at rest at once.
    #[gpui::test]
    fn a_popup_rests_at_once_where_motion_is_off(cx: &mut TestAppContext) {
        let cx = window(cx, Placement::Bottom);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        let start = probe(cx);
        cx.executor().advance_clock(DURATION * 2);
        assert_eq!(probe(cx), start);
    }

    #[test]
    fn a_corner_anchored_popup_lies_on_its_anchor_side() {
        assert_eq!(anchor_side(Anchor::TopLeft), Placement::Bottom);
        assert_eq!(anchor_side(Anchor::BottomRight), Placement::Top);
        assert_eq!(anchor_side(Anchor::LeftCenter), Placement::Right);
        assert_eq!(anchor_side(Anchor::RightCenter), Placement::Left);
    }
}
