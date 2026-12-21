//! How the app moves, as the TypeScript client's motion tokens (`styles.css`, Motion) and
//! `useMotion` (`features/layout/motion.ts`) decide it; see `client/docs/architecture/motion.md`.
//!
//! Two settings decide it. The reader's animation speed (`MOTION_SPEED`, kept with the front
//! account) stretches or shortens every animation, and at 0 turns animations off. The device's
//! own "reduce motion" setting keeps fades but drops travel and growth: the distances and scales
//! below go to nothing, where gpui-kit on its own would stop every animation. Every animation
//! reaches the speed through GPUI's [`App::motion_scale`], which scales each [`Animation`]'s
//! duration (and gpui-kit's transitions and springs) wherever it was written, and off through
//! [`App::reduce_motion`], under which GPUI draws each one's last frame at once.
//! gpui-kit's own tokens (`Theme::motion`) are set from the same two, so its dialogs and
//! popovers travel no distance on a device that reduces motion.

use aspen_client_core::preferences::MOTION_SPEED;
use aspen_client_core::sync::Sync;
use gpui_kit::base::animation::cubic_bezier;
use gpui_kit::base::{
    LayoutDirection, PopupArrival, PopupDeparture, ReduceMotionPreference, SystemReducedMotion,
    set_reduce_motion_preference,
};
use gpui_kit::component::Theme;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;
use web_time::Instant;

/// The durations at the normal speed, as the TypeScript client's tokens hold them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    /// `--motion-fast`: something leaving, a popover arriving.
    Fast,
    /// `--motion-base`: most things arriving.
    Base,
    /// `--motion-slow`: a panel's slide, a pop.
    Slow,
    /// `--motion-settle`: something settling into place under a press.
    Settle,
    /// `--motion-highlight`: a highlight, which must last long enough to be seen.
    Highlight,
}

impl Token {
    /// The duration at the normal speed, which [`App::motion_scale`] stretches as an
    /// [`Animation`] is drawn.
    pub const fn written(self) -> Duration {
        match self {
            Token::Fast => Duration::from_millis(160),
            Token::Base => Duration::from_millis(200),
            Token::Slow => Duration::from_millis(270),
            Token::Settle => Duration::from_millis(300),
            Token::Highlight => Duration::from_millis(1600),
        }
    }
}

/// `--motion-ease-out`'s control points.
const EASE_OUT: [f32; 4] = [0.2, 0., 0., 1.];
/// `--motion-ease-in`'s control points.
const EASE_IN: [f32; 4] = [0.4, 0., 1., 1.];
/// The curve a deleted message's space closes on (`DepartingSpace`).
const CLOSE: [f32; 4] = [0.4, 0., 0.2, 1.];

/// `--motion-ease-out`, which things arriving take: quick to start, settling into place.
pub fn ease_out(progress: f32) -> f32 {
    let [x1, y1, x2, y2] = EASE_OUT;
    cubic_bezier(x1, y1, x2, y2)(progress)
}

/// `--motion-ease-in`, which things leaving take: slow to start, quickening as they go.
pub fn ease_in(progress: f32) -> f32 {
    let [x1, y1, x2, y2] = EASE_IN;
    cubic_bezier(x1, y1, x2, y2)(progress)
}

/// A curve as gpui-kit's motion tokens hold one.
fn kit_curve([x1, y1, x2, y2]: [f32; 4]) -> gpui_kit::base::Easing {
    gpui_kit::base::Easing::cubic_bezier(x1, y1, x2, y2).expect("the tokens' curves are valid")
}

/// How far something travels as it appears, in pixels (`--motion-distance`).
const DISTANCE: f32 = 4.;
/// How far a panel slides in from its edge (`--motion-panel-distance`).
const PANEL_DISTANCE: f32 = 24.;
/// What something growing into place starts at (`--motion-zoom`).
const ZOOM: f32 = 0.96;
/// How far something that changed swells at its height (`--motion-pop`).
const POP: f32 = 1.18;

/// How the app may move now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    /// The reader's animation speed: 0 for off, else a multiple of the normal speed up to
    /// `MAX_MOTION_SPEED`.
    pub speed: f64,
    /// The device asks to reduce motion: things may fade, but not travel or grow.
    pub reduced: bool,
    /// Every animation is drawn at once, whatever the reader chose: the drivers, whose
    /// executor's clock stands still, set it so what they show is settled.
    pub still: bool,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            speed: 1.,
            reduced: false,
            still: false,
        }
    }
}

impl Global for Motion {}

impl Motion {
    pub fn of(cx: &App) -> Motion {
        cx.try_global::<Motion>().copied().unwrap_or_default()
    }

    /// Animations are off: everything happens at once.
    pub fn off(self) -> bool {
        self.still || self.speed == 0.
    }

    /// How much longer than written each animation takes (0.5 at twice the speed).
    pub fn scale(self) -> f32 {
        if self.speed > 0. {
            (1. / self.speed) as f32
        } else {
            1.
        }
    }

    /// `token`'s duration as drawn now, for motion the app times itself rather than through an
    /// [`Animation`] (a timer ending a highlight): nothing when animations are off.
    pub fn duration(self, token: Token) -> Duration {
        if self.off() {
            Duration::ZERO
        } else {
            token.written().mul_f32(self.scale())
        }
    }

    /// How far something travels as it appears: nothing where the device reduces motion.
    pub fn distance(self) -> Pixels {
        px(if self.travels() { DISTANCE } else { 0. })
    }

    /// How far a panel slides in from its edge: nothing where the device reduces motion.
    pub fn panel_distance(self) -> Pixels {
        px(if self.travels() { PANEL_DISTANCE } else { 0. })
    }

    /// What something growing into place starts at: its own size where motion is reduced.
    pub fn zoom(self) -> f32 {
        if self.travels() { ZOOM } else { 1. }
    }

    /// How far something that changed swells: not at all where motion is reduced.
    pub fn pop(self) -> f32 {
        if self.travels() { POP } else { 1. }
    }

    /// Whether things travel and grow as they move, rather than only fading.
    pub fn travels(self) -> bool {
        !self.reduced && !self.off()
    }
}

/// Where and how an element is drawn against its laid-out place, as a CSS `transform` and
/// `opacity` draw one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// How far from its laid-out place it is drawn.
    pub offset: Point<Pixels>,
    /// How opaque it is drawn, from 0 (unseen) to 1, multiplied into what it holds.
    pub opacity: f32,
    /// How large it is drawn against its laid-out size, about its centre.
    pub scale: f32,
}

impl Pose {
    /// Drawn where and as it was laid out.
    pub const REST: Pose = Pose {
        offset: Point {
            x: Pixels::ZERO,
            y: Pixels::ZERO,
        },
        opacity: 1.,
        scale: 1.,
    };
}

/// An element drawn in a [`Pose`] without moving anything around it: what it holds is hit,
/// focused, and found by assistive technology where it is moved to, but at its laid-out size,
/// the scale being only drawn.
pub struct Moved {
    child: AnyElement,
    pose: Pose,
}

impl Moved {
    pub fn new(child: impl IntoElement) -> Self {
        Self {
            child: child.into_any_element(),
            pose: Pose::REST,
        }
    }

    pub fn pose(mut self, pose: Pose) -> Self {
        self.pose = pose;
        self
    }
}

impl Element for Moved {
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
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        prepaint_posed(&mut self.child, self.pose, window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        paint_posed(&mut self.child, bounds, self.pose, window, cx);
    }
}

fn prepaint_posed(child: &mut AnyElement, pose: Pose, window: &mut Window, cx: &mut App) {
    window.with_element_offset(pose.offset, |window| child.prepaint(window, cx));
}

/// Paints `child`, laid out at `bounds`, in `pose`, as [`prepaint_posed`] placed it.
fn paint_posed(
    child: &mut AnyElement,
    bounds: Bounds<Pixels>,
    pose: Pose,
    window: &mut Window,
    cx: &mut App,
) {
    let opacity = (pose.opacity < 1.).then_some(pose.opacity.max(0.));
    window.with_element_opacity(opacity, |window| {
        window.with_element_scale(bounds.center() + pose.offset, pose.scale, |window| {
            child.paint(window, cx)
        })
    });
}

/// How something appears, as the TypeScript client's `motion-*` utilities draw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appear {
    /// `motion-rise`: fades in, rising into place from just below.
    Rise,
    /// `motion-drop`: fades in, dropping into place from just above.
    Drop,
    /// `motion-fade`: fades in where it is.
    Fade,
    /// `motion-grow`: fades in, growing into place from a little smaller.
    Grow,
    /// `motion-from-end`: a panel at the inline end, sliding in from that edge.
    FromEnd,
}

impl Appear {
    fn token(self) -> Token {
        match self {
            Appear::Rise | Appear::Drop | Appear::Fade | Appear::Grow => Token::Base,
            Appear::FromEnd => Token::Slow,
        }
    }

    /// How it starts, which `aspen-arrive` eases from to its place.
    fn from(self, motion: Motion, rtl: bool) -> Pose {
        let offset = match self {
            Appear::Rise => point(px(0.), motion.distance()),
            Appear::Drop => point(px(0.), -motion.distance()),
            Appear::Fade | Appear::Grow => Point::default(),
            Appear::FromEnd if rtl => point(-motion.panel_distance(), px(0.)),
            Appear::FromEnd => point(motion.panel_distance(), px(0.)),
        };
        let scale = match self {
            Appear::Grow => motion.zoom(),
            Appear::Rise | Appear::Drop | Appear::Fade | Appear::FromEnd => 1.,
        };
        Pose {
            offset,
            opacity: 0.,
            scale,
        }
    }
}

/// The pose `progress` of the way from `from` to rest, eased out.
fn arriving(from: Pose, progress: f32) -> Pose {
    let rest = 1. - progress;
    Pose {
        offset: point(from.offset.x * rest, from.offset.y * rest),
        opacity: progress,
        scale: 1. + (from.scale - 1.) * rest,
    }
}

/// `aspen-pop`'s pose `progress` of the way through: swelling to `pop` at its height, halfway,
/// and back, each half eased out as a CSS keyframe's segment is.
fn popping(pop: f32, progress: f32) -> Pose {
    let swell = if progress < 0.5 {
        ease_out(progress * 2.)
    } else {
        1. - ease_out((progress - 0.5) * 2.)
    };
    Pose {
        scale: 1. + (pop - 1.) * swell,
        ..Pose::REST
    }
}

/// Draws `element` appearing `how`, from the first frame it is drawn under `id` until it
/// settles, at the reader's animation speed; with animations off it is drawn in place at once.
/// The motion starts again when `element` is drawn after a frame without it, so `id` names
/// one appearance: a row that appears again names a new one.
pub fn appear(
    id: impl Into<ElementId>,
    how: Appear,
    element: impl IntoElement,
    cx: &App,
) -> AnimationElement<Moved> {
    let from = how.from(Motion::of(cx), LayoutDirection::global(cx).is_rtl());
    Moved::new(element).with_animation(
        id,
        Animation::new(how.token().written()).with_easing(ease_out),
        move |moved, progress| moved.pose(arriving(from, progress)),
    )
}

/// Draws `element` appearing `how` since `started`, an instant on the executor's clock that the
/// caller keeps, rather than since it was first drawn, as [`appear`] does: for a row of a list
/// that draws only the rows near its view, which would otherwise appear afresh each time it is
/// scrolled back into view. Drawn settled once the motion is over, or with animations off.
pub fn appearing_since(
    started: Instant,
    how: Appear,
    element: impl IntoElement,
    cx: &App,
) -> Timed {
    let from = how.from(Motion::of(cx), LayoutDirection::global(cx).is_rtl());
    Timed {
        child: element.into_any_element(),
        started,
        token: how.token(),
        pose_at: Box::new(move |progress| arriving(from, ease_out(progress))),
        pose: Pose::REST,
    }
}

/// Whether something that began appearing at `started` has settled by `now`, at the reader's
/// animation speed: a caller of [`appearing_since`] may then draw it as it is.
pub fn appeared(started: Instant, how: Appear, now: Instant, cx: &App) -> bool {
    over(started, how.token(), now, cx)
}

fn over(started: Instant, token: Token, now: Instant, cx: &App) -> bool {
    cx.reduce_motion()
        || now.saturating_duration_since(started) >= token.written().mul_f32(cx.motion_scale())
}

/// How far, from 0 to 1, a motion over `token` begun at `started` has gone on the executor's
/// clock at the reader's animation speed: all the way with animations off.
fn progress(started: Instant, token: Token, cx: &App) -> f32 {
    if cx.reduce_motion() {
        return 1.;
    }
    let elapsed = cx
        .background_executor()
        .now()
        .saturating_duration_since(started)
        .div_f32(cx.motion_scale());
    (elapsed.as_secs_f32() / token.written().as_secs_f32()).min(1.)
}

/// How far, eased out from 0 to 1, a motion over `token` begun at `started` has gone on the
/// executor's clock at the reader's animation speed; `None` once it is over, and at once with
/// animations off.
pub fn easing(started: Instant, token: Token, cx: &App) -> Option<f32> {
    let progress = progress(started, token, cx);
    (progress < 1.).then(|| ease_out(progress))
}

/// How tall a space begun closing at `started` still is, from `height` to nothing over
/// `--motion-base` on the curve `DepartingSpace` closes one on; `None` once it has closed, and at
/// once with animations off.
pub fn closing(started: Instant, height: Pixels, cx: &App) -> Option<Pixels> {
    let progress = progress(started, Token::Base, cx);
    let [x1, y1, x2, y2] = CLOSE;
    (progress < 1.).then(|| height * (1. - cubic_bezier(x1, y1, x2, y2)(progress)))
}

/// An element drawn through [`appearing_since`], posed by how far its motion has gone on the
/// executor's clock.
pub struct Timed {
    child: AnyElement,
    started: Instant,
    token: Token,
    /// Its pose at a progress from 0 to 1, linear in time.
    pose_at: Box<dyn Fn(f32) -> Pose>,
    /// Its pose this frame, as its prepaint found.
    pose: Pose,
}

impl Element for Timed {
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
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let progress = progress(self.started, self.token, cx);
        if progress < 1. {
            window.request_animation_frame();
        }
        self.pose = (self.pose_at)(progress);
        prepaint_posed(&mut self.child, self.pose, window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        paint_posed(&mut self.child, bounds, self.pose, window, cx);
    }
}

/// The pops of a set of counts drawn together, each of which swells as it grows
/// (`useGrowthKey`): a count seen for the first time has not grown, and one that falls does not
/// pop. Name each count with [`Pops::count`] or [`Pops::arrival`], draw what shows it through
/// the [`Pop`] answered, and draw the whole through [`Pops::watch`], which keeps what was seen
/// for as long as it is drawn from one frame to the next, as a mounted React component keeps
/// its state: drawn again after a frame without it, nothing it shows has grown.
#[derive(Default)]
pub struct Pops {
    watched: Vec<Watched>,
}

struct Watched {
    key: SharedString,
    count: u64,
    /// Whether its first sighting pops, after the set's first frame.
    arrival: bool,
    pop: Pop,
}

/// When something shown through [`Pops`] began popping, as its set found while laid out.
#[derive(Clone, Default)]
pub struct Pop(Rc<Cell<Option<Instant>>>);

impl Pops {
    /// The pop of a count, named `key` among the set's: it pops each time the count grows.
    pub fn count(&mut self, key: impl Into<SharedString>, count: u64) -> Pop {
        self.watch_one(key.into(), count, false)
    }

    /// The pop of something named `key` that pops as it comes while the set is drawn, as a
    /// reaction added to a message on screen does, but not with the set's first frame.
    pub fn arrival(&mut self, key: impl Into<SharedString>) -> Pop {
        self.watch_one(key.into(), 1, true)
    }

    fn watch_one(&mut self, key: SharedString, count: u64, arrival: bool) -> Pop {
        let pop = Pop::default();
        self.watched.push(Watched {
            key,
            count,
            arrival,
            pop: pop.clone(),
        });
        pop
    }

    /// Draws `child`, which holds the pops answered, under `id`; with no child it takes no
    /// room, but keeps what it saw, so a count that comes back from nothing pops.
    pub fn watch(self, id: impl Into<ElementId>, child: Option<AnyElement>) -> Watching {
        Watching {
            id: id.into(),
            watched: self.watched,
            child,
        }
    }
}

impl Pop {
    /// Draws `element` popping as its count grows.
    pub fn draw(self, element: impl IntoElement) -> Popping {
        Popping {
            child: element.into_any_element(),
            started: self,
            pose: Pose::REST,
        }
    }
}

/// What a [`Watching`] saw of its counts when last drawn.
#[derive(Default)]
struct Seen {
    /// Each count as last drawn, and when it last grew.
    counts: HashMap<SharedString, (u64, Option<Instant>)>,
}

/// A set of counts drawn through [`Pops::watch`].
pub struct Watching {
    id: ElementId,
    watched: Vec<Watched>,
    child: Option<AnyElement>,
}

impl Element for Watching {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let now = cx.background_executor().now();
        let watched = std::mem::take(&mut self.watched);
        window.with_element_state(
            id.expect("a watching element has an id"),
            |seen: Option<Seen>, _| {
                let first = seen.is_none();
                let mut seen = seen.unwrap_or_default();
                let mut counts = HashMap::with_capacity(watched.len());
                for watched in watched {
                    let (was, grew) = seen
                        .counts
                        .get(&watched.key)
                        .copied()
                        .unwrap_or((watched.count, (watched.arrival && !first).then_some(now)));
                    let grew = if watched.count > was { Some(now) } else { grew };
                    watched
                        .pop
                        .0
                        .set(grew.filter(|grew| !over(*grew, Token::Slow, now, cx)));
                    counts.insert(watched.key, (watched.count, grew));
                }
                seen.counts = counts;
                ((), seen)
            },
        );
        let layout = match &mut self.child {
            Some(child) => child.request_layout(window, cx),
            None => window.request_layout(
                Style {
                    display: Display::None,
                    ..Style::default()
                },
                [],
                cx,
            ),
        };
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.prepaint(window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.paint(window, cx);
        }
    }
}

/// An element drawn through [`Pop::draw`].
pub struct Popping {
    child: AnyElement,
    started: Pop,
    /// Its pose this frame, as its prepaint found.
    pose: Pose,
}

impl Element for Popping {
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
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.pose = match self.started.0.get() {
            Some(started) => {
                let progress = progress(started, Token::Slow, cx);
                if progress < 1. {
                    window.request_animation_frame();
                }
                popping(Motion::of(cx).pop(), progress)
            }
            None => Pose::REST,
        };
        prepaint_posed(&mut self.child, self.pose, window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        paint_posed(&mut self.child, bounds, self.pose, window, cx);
    }
}

/// Draws what `draw` makes of an amount that follows `target` over `token`'s duration rather
/// than jumping to it, as a CSS transition of one property does (`transition-shadow`, say):
/// a change caught halfway turns back from where it is. It goes at once with animations off,
/// and goes on where the device reduces motion, being no travel. `id` names the amount, which
/// is kept while the element is drawn.
pub fn transitioned(
    id: impl Into<ElementId>,
    target: f32,
    token: Token,
    draw: impl FnOnce(f32) -> AnyElement + 'static,
) -> Transitioned {
    Transitioned {
        id: id.into(),
        target,
        token,
        draw: Some(Box::new(draw)),
        child: None,
    }
}

/// An element drawn through [`transitioned`].
pub struct Transitioned {
    id: ElementId,
    target: f32,
    token: Token,
    draw: Option<Box<dyn FnOnce(f32) -> AnyElement>>,
    child: Option<AnyElement>,
}

impl Element for Transitioned {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let amount = gpui_kit::base::transition(
            "amount",
            self.target,
            gpui_kit::base::Transition::new(self.token.written())
                .ease(ease_out)
                .reduced_motion(gpui_kit::base::ReducedMotion::Continue),
            window,
            cx,
        );
        let draw = self.draw.take().expect("laid out once");
        let child = self.child.insert(draw(amount));
        (child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.prepaint(window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.paint(window, cx);
        }
    }
}

/// The rows of a list that glide to their new places when the list's order changes, as when a
/// drag drops one or a folder opens above them, rather than jumping (`useReorderGlide`): each
/// row that moved is drawn from where it was and eases into place over `--motion-base`. Hold one
/// per list, call [`Glides::order`] with the list's keys as it renders, and draw each row through
/// [`Glides::row`]. Nothing glides with animations off or where the device reduces motion.
#[derive(Clone, Default)]
pub struct Glides(Rc<RefCell<GlideState>>);

#[derive(Default)]
struct GlideState {
    /// The keys of the rows in their order as last rendered.
    order: Vec<SharedString>,
    /// Whether the order rendered last differs from the one before it.
    changed: bool,
    rows: HashMap<SharedString, Glide>,
}

#[derive(Default)]
struct Glide {
    /// Where its layout put the row's top in the last frame drawn.
    top: Option<Pixels>,
    /// How far from its place the glide began, and when.
    from: Pixels,
    started: Option<Instant>,
}

impl Glide {
    /// How far from its place the row is drawn at `now`.
    fn offset(&self, now: Instant, scale: f32) -> Option<Pixels> {
        let started = self.started?;
        let elapsed = now.saturating_duration_since(started).div_f32(scale);
        let progress = elapsed.as_secs_f32() / Token::Base.written().as_secs_f32();
        (progress < 1.).then(|| self.from * (1. - ease_out(progress)))
    }
}

impl Glides {
    /// Takes the list's order as it renders, the keys of its rows from first to last.
    pub fn order(&self, keys: impl IntoIterator<Item = impl Into<SharedString>>) {
        let keys: Vec<SharedString> = keys.into_iter().map(Into::into).collect();
        let mut state = self.0.borrow_mut();
        state.changed = keys != state.order;
        if state.changed {
            let kept: HashSet<&SharedString> = keys.iter().collect();
            state.rows.retain(|key, _| kept.contains(key));
            state.order = keys;
        }
    }

    /// Draws `row`, the list's row of `key`, gliding to its new place once the order changes.
    pub fn row(&self, key: impl Into<SharedString>, row: impl IntoElement) -> Glided {
        Glided {
            glides: self.clone(),
            key: key.into(),
            child: row.into_any_element(),
        }
    }
}

/// A row drawn through [`Glides::row`].
pub struct Glided {
    glides: Glides,
    key: SharedString,
    child: AnyElement,
}

impl Element for Glided {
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
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let now = cx.background_executor().now();
        let scale = cx.motion_scale();
        let travels = Motion::of(cx).travels();
        let offset = {
            let mut state = self.glides.0.borrow_mut();
            let changed = state.changed;
            let glide = state.rows.entry(self.key.clone()).or_default();
            let top = bounds.origin.y;
            if let Some(was) = glide.top
                && changed
                && was != top
                && travels
            {
                // From where it is drawn now, so a glide caught by another goes on smoothly.
                let drawn = glide.offset(now, scale).unwrap_or_default();
                glide.from = was + drawn - top;
                glide.started = Some(now);
            }
            glide.top = Some(top);
            if !travels {
                glide.started = None;
            }
            glide.offset(now, scale)
        };
        match offset {
            Some(offset) => {
                window.request_animation_frame();
                window.with_element_offset(point(px(0.), offset), |window| {
                    self.child.prepaint(window, cx);
                });
            }
            None => {
                self.child.prepaint(window, cx);
            }
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// Which rows of a folding list a reader's unfolding revealed, which drop into place as they
/// appear: the channels of a category unfolded since it was first drawn, but for those shown
/// while it was folded (`ChannelSidebar`'s `unfolded`). Hold one per folding list and tell it,
/// as the list renders, whether it is folded and which rows it shows.
pub struct Unfolding<K> {
    /// Whether the list was folded when last drawn; `None` before it first was.
    folded: Option<bool>,
    /// The rows shown when last drawn.
    shown: HashSet<K>,
    /// The rows the last unfolding revealed.
    revealed: HashSet<K>,
}

impl<K> Default for Unfolding<K> {
    fn default() -> Self {
        Self {
            folded: None,
            shown: HashSet::new(),
            revealed: HashSet::new(),
        }
    }
}

impl<K: Clone + Eq + std::hash::Hash> Unfolding<K> {
    /// Takes the list as it renders: `folded`, showing `shown`.
    pub fn note(&mut self, folded: bool, shown: impl IntoIterator<Item = K>) {
        let shown: HashSet<K> = shown.into_iter().collect();
        if folded {
            self.revealed.clear();
        } else if self.folded == Some(true) {
            self.revealed = shown.difference(&self.shown).cloned().collect();
        }
        self.folded = Some(folded);
        self.shown = shown;
    }

    /// Whether `row` came into view as the list was unfolded, and drops into place.
    pub fn revealed(&self, row: &K) -> bool {
        self.revealed.contains(row)
    }
}

/// Marks [`install`] done.
struct Following;

impl Global for Following {}

/// Changes how the app moves and puts every window's motion in step with it.
fn set(change: impl FnOnce(&mut Motion), cx: &mut App) {
    let mut motion = Motion::of(cx);
    change(&mut motion);
    if cx.try_global::<Motion>() == Some(&motion) {
        return;
    }
    cx.set_global(motion);
    apply(motion, cx);
}

fn apply(motion: Motion, cx: &mut App) {
    cx.set_motion_scale(motion.scale());
    // An explicit choice, which gpui-kit's own reading of the device's setting leaves alone.
    set_reduce_motion_preference(
        if motion.off() {
            ReduceMotionPreference::Reduce
        } else {
            ReduceMotionPreference::Allow
        },
        cx,
    );
    // Every popover, menu, select list, and tooltip arrives from the side it opened on, as the
    // TypeScript client's `[data-placement]` rule moves them.
    cx.set_global(PopupArrival {
        duration: Token::Fast.written(),
        distance: motion.distance(),
        easing: kit_curve(EASE_OUT),
    });
    // And, closed, fades out where it rested (`[data-exiting]`), kept drawn until it has.
    cx.set_global(PopupDeparture {
        duration: Token::Fast.written(),
        easing: kit_curve(EASE_IN),
    });
    Theme::update(cx, |theme| {
        let tokens = &mut theme.motion;
        // gpui-kit's dialogs, sheets, and transitions keep the TypeScript client's durations and
        // curves.
        tokens.duration_fast = Token::Fast.written();
        tokens.duration_normal = Token::Base.written();
        tokens.duration_slow = Token::Slow.written();
        tokens.easing_enter = kit_curve(EASE_OUT);
        tokens.easing_exit = kit_curve(EASE_IN);
        tokens.easing_move = kit_curve(EASE_OUT);
        tokens.zoom_enter = motion.zoom();
        if motion.travels() {
            let written = gpui_kit::component::MotionTokens::default();
            tokens.distance_short = written.distance_short;
            tokens.distance_medium = written.distance_medium;
        } else {
            tokens.distance_short = rems(0.);
            tokens.distance_medium = rems(0.);
        }
    });
}

/// Follows the account's animation speed, once its preferences are read; until then the speed
/// stays as it was. Called for the account in front of the window, whose preferences the app
/// follows.
pub fn follow_account(sync: &Sync, cx: &mut App) {
    let preferences = sync.preferences();
    if !preferences.account_loaded() {
        return;
    }
    let speed = preferences.account(&MOTION_SPEED);
    drop(preferences);
    set(|motion| motion.speed = speed, cx);
}

/// Draws every animation at once from now on, whatever the reader and the device ask for: the
/// drivers' executor clock stands still, so motion would never finish there.
pub fn hold_still(still: bool, cx: &mut App) {
    set(|motion| motion.still = still, cx);
}

/// Takes GPUI's "reduce motion" flag over for the app's own two settings and follows the
/// device's reduce-motion setting, which gpui-kit reads on each desktop (macOS's Reduce motion,
/// Windows' Animation effects, the desktop portal's `reduced-motion` on Linux) and which in a
/// browser is read here, either reported as [`SystemReducedMotion`]. Called once, before the first
/// window draws.
pub fn install(cx: &mut App) {
    if cx.has_global::<Following>() {
        return;
    }
    cx.set_global(Following);
    #[cfg(target_family = "wasm")]
    follow_browser(cx);
    let follow = |cx: &mut App| {
        let reduced = cx
            .try_global::<SystemReducedMotion>()
            .is_some_and(|system| system.0);
        set(|motion| motion.reduced = reduced, cx);
    };
    follow(cx);
    cx.observe_global::<SystemReducedMotion>(follow).detach();
    apply(Motion::of(cx), cx);
}

/// Reports what the browser says of the device's reduce-motion setting, now and as it changes.
#[cfg(target_family = "wasm")]
fn follow_browser(cx: &mut App) {
    use futures::StreamExt as _;

    let Some(reduce) = crate::web_page::MediaQuery::new("(prefers-reduced-motion: reduce)") else {
        return;
    };
    let mut changes = reduce.changes();
    cx.set_global(SystemReducedMotion(reduce.matches()));
    cx.spawn(async move |cx| {
        while changes.next().await.is_some() {
            cx.update(|cx| cx.set_global(SystemReducedMotion(reduce.matches())));
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{Appear, Motion, Moved, Pop, Pops, Pose, Token, arriving, hold_still, popping};
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::{
        AppContext as _, Context, HeadlessAppContext, IntoElement, ParentElement as _, Render,
        ScaledPixels, Styled as _, Window, div, point, px, size,
    };
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::time::Duration;

    #[test]
    fn a_pop_swells_to_its_height_halfway_and_settles_back() {
        assert_eq!(popping(1.18, 0.).scale, 1.);
        assert_eq!(popping(1.18, 0.5).scale, 1.18);
        assert_eq!(popping(1.18, 1.).scale, 1.);
        assert!(popping(1.18, 0.25).scale > 1.09, "each half is eased out");
        assert_eq!(popping(1., 0.5), Pose::REST, "reduced motion does not pop");
    }

    #[test]
    fn an_arrival_starts_from_its_pose_and_ends_at_rest() {
        let from = Appear::Grow.from(Motion::default(), false);
        assert_eq!(arriving(from, 0.).scale, 0.96);
        assert_eq!(arriving(from, 0.).opacity, 0.);
        assert_eq!(arriving(from, 1.), Pose::REST);
        let from = Appear::FromEnd.from(Motion::default(), true);
        assert_eq!(
            from.offset.x,
            px(-24.),
            "from the inline end, on the left in RTL"
        );
    }

    /// Draws a square in a pose, at (40, 40) and 20 pixels a side as laid out.
    struct Posed(Pose);

    impl Render for Posed {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .pt(px(40.))
                .pl(px(40.))
                .child(Moved::new(div().size(px(20.)).bg(gpui_kit::red())).pose(self.0))
        }
    }

    /// A pose's scale is drawn about the element's centre, after its offset, and its layout is
    /// left as it was.
    #[test]
    fn a_pose_scales_what_is_painted_about_its_centre() {
        let mut cx = crate::selectable::tests::headless();
        let pose = Pose {
            offset: point(px(10.), px(0.)),
            opacity: 1.,
            scale: 2.,
        };
        let window = cx
            .open_window(size(px(200.), px(200.)), move |_, cx| {
                cx.new(|_| Posed(pose))
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            let _ = window.draw(cx);
            let scale_factor = window.scale_factor();
            let quads = window.painted_quads();
            let square = quads.last().expect("the square is painted");
            let device = |pixels: f32| ScaledPixels(pixels * scale_factor);
            // Laid out at 40..60, moved 10 to 50..70, then doubled about 60 to 40..80.
            assert_eq!(square.bounds.origin.x, device(40.));
            assert_eq!(square.bounds.origin.y, device(30.));
            assert_eq!(square.bounds.size.width, device(40.));
            assert_eq!(square.bounds.size.height, device(40.));
        })
        .unwrap();
    }

    /// Draws one count watched through [`Pops`], keeping the pop it answered.
    struct Counted {
        count: Rc<Cell<u64>>,
        shown: Rc<Cell<bool>>,
        pop: Rc<RefCell<Pop>>,
    }

    impl Render for Counted {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut pops = Pops::default();
            let pop = pops.count("count", self.count.get());
            let arrived = pops.arrival("chip");
            *self.pop.borrow_mut() = pop.clone();
            let drawn = div()
                .child(pop.draw(div().size(px(10.))))
                .child(arrived.draw(div().size(px(10.))));
            div().size_full().when(self.shown.get(), |root| {
                root.child(pops.watch("counted", Some(drawn.into_any_element())))
            })
        }
    }

    #[test]
    fn a_count_pops_as_it_grows_while_drawn() {
        let mut cx = crate::selectable::tests::headless();
        cx.update(|cx| hold_still(false, cx));
        let (count, shown, pop) = (
            Rc::new(Cell::new(1)),
            Rc::new(Cell::new(true)),
            Rc::new(RefCell::new(Pop::default())),
        );
        let view = Counted {
            count: count.clone(),
            shown: shown.clone(),
            pop: pop.clone(),
        };
        let window = cx
            .open_window(size(px(100.), px(100.)), move |_, cx| cx.new(|_| view))
            .unwrap();
        let draw = |cx: &mut HeadlessAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            })
            .unwrap();
            pop.borrow().0.get().is_some()
        };
        assert!(!draw(&mut cx), "a count seen first has not grown");
        assert!(!draw(&mut cx), "nor has one that stays");
        count.set(2);
        assert!(draw(&mut cx), "a count that grows pops");
        cx.advance_clock(Duration::from_millis(300));
        assert!(!draw(&mut cx), "and settles over --motion-slow");
        count.set(1);
        assert!(!draw(&mut cx), "a count that falls does not pop");
        shown.set(false);
        draw(&mut cx);
        shown.set(true);
        count.set(3);
        assert!(
            !draw(&mut cx),
            "drawn again after a frame without it, it has seen nothing grow"
        );
    }

    #[test]
    fn the_speed_scales_durations_and_off_ends_them() {
        let normal = Motion::default();
        assert_eq!(normal.duration(Token::Base), Duration::from_millis(200));
        let fast = Motion {
            speed: 2.,
            ..normal
        };
        assert_eq!(fast.scale(), 0.5);
        assert_eq!(fast.duration(Token::Highlight), Duration::from_millis(800));
        let slow = Motion {
            speed: 0.25,
            ..normal
        };
        assert_eq!(slow.duration(Token::Slow), Duration::from_millis(1080));
        let off = Motion {
            speed: 0.,
            ..normal
        };
        assert!(off.off());
        assert_eq!(off.duration(Token::Highlight), Duration::ZERO);
        assert_eq!(
            off.scale(),
            1.,
            "off is reduce_motion, never a scale of zero"
        );
        assert!(
            Motion {
                still: true,
                ..normal
            }
            .off()
        );
    }

    /// A device that reduces motion keeps the fades at their speed and drops travel and growth.
    #[test]
    fn reduced_motion_fades_without_travelling() {
        let reduced = Motion {
            reduced: true,
            ..Motion::default()
        };
        assert!(!reduced.off());
        assert_eq!(reduced.duration(Token::Base), Duration::from_millis(200));
        assert_eq!(reduced.distance(), px(0.));
        assert_eq!(reduced.panel_distance(), px(0.));
        assert_eq!(reduced.zoom(), 1.);
        assert_eq!(reduced.pop(), 1.);
        let normal = Motion::default();
        assert_eq!(normal.distance(), px(4.));
        assert_eq!(normal.panel_distance(), px(24.));
        assert_eq!(normal.zoom(), 0.96);
        assert_eq!(normal.pop(), 1.18);
    }
}
