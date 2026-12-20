//! Aspen fork: a dialog drawn as a sheet across the bottom of the window, sliding up over the
//! darkened window: a touch screen's menus and pickers. It shows a handle rather than a title,
//! which names it for assistive technology alone, and is put away by a press above it, a pull
//! down, Escape, or the platform's back gesture. It keeps clear of the system bars and the
//! on-screen keyboard.

use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Duration};

#[cfg(not(target_family = "wasm"))]
use std::time::Instant;
#[cfg(target_family = "wasm")]
use web_time::Instant;

use gpui::{
    AnyElement, App, BackGestureEvent, BackGesturePhase, Bounds, DispatchPhase, Element, ElementId,
    FocusHandle, GlobalElementId, InspectorElementId, InteractiveElement as _, IntoElement,
    LayoutId, ParentElement as _, Pixels, Point, ScrollEvent, ScrollHandle, ScrollSource,
    StatefulInteractiveElement as _, Styled as _, TouchPhase, Window, anchored, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_base::{
    ElementExt as _, TestSupportExt as _,
    motion::{Transition, TransitionState},
};

use super::{Cancel, Dialog, overlay_color};
use crate::{ActiveTheme as _, StyledExt as _, sheet::Sheet, v_flex};

/// How fast a finger must be moving as it lifts to throw the sheet its way, in pixels per
/// millisecond.
const THROW: f32 = 0.3;

/// How far back from its lift a finger's moves count toward how fast it was moving.
const THROW_WINDOW: Duration = Duration::from_millis(100);

/// A finger that has not moved for this long as it lifts had come to rest.
const AT_REST: Duration = Duration::from_millis(40);

/// The most of the room it has that a sheet takes, leaving the window above it to press.
const MOST_OF_ROOM: f32 = 0.85;

/// Whether what is under a finger at the given place can still scroll up, so a pull down there
/// scrolls it rather than moving the sheet.
pub(crate) type ScrollsUp = Rc<dyn Fn(Point<Pixels>, &App) -> bool>;

/// A sheet's own options.
#[derive(Clone, Default)]
pub(crate) struct BottomSheetProps {
    pub(super) scrolls_up: Option<ScrollsUp>,
}

/// What a finger is doing to the sheet, from its pan's start to the next one's: content thrown
/// goes on scrolling by the same pan after the finger has lifted.
#[derive(Default)]
enum Finger {
    /// Nothing, or a pan that has not moved yet.
    #[default]
    Away,
    /// Panning what the sheet holds, or nothing, or lifted off a pull.
    Elsewhere,
    Pulling {
        pulled: Pixels,
        moves: VecDeque<(Instant, Pixels)>,
    },
}

/// How far down a finger has the sheet, kept for as long as the sheet is open.
#[derive(Default)]
pub(super) struct Pull {
    finger: Finger,
    /// How far down a finger that put the sheet away left it, from where it slides out.
    left_at: Pixels,
    eased: TransitionState<f32>,
    /// How tall the sheet was last laid out.
    height: Pixels,
    scroll: ScrollHandle,
}

impl Pull {
    /// How far down the sheet is drawn now: with the finger, and settling back once let go.
    fn sample(
        &self,
        closing: bool,
        settles: Transition,
        window: &mut Window,
        cx: &mut App,
    ) -> Pixels {
        let (target, transition) = match &self.finger {
            Finger::Pulling { pulled, .. } => (*pulled, Transition::new(Duration::ZERO)),
            Finger::Away | Finger::Elsewhere if closing => (self.left_at, settles),
            Finger::Away | Finger::Elsewhere => (px(0.), settles),
        };
        px(self
            .eased
            .sample(f32::from(target), transition, window, cx)
            .value)
    }

    /// How fast the finger was moving downward as it lifted, in pixels per millisecond.
    fn speed(moves: &VecDeque<(Instant, Pixels)>, now: Instant) -> f32 {
        let (Some((first, from)), Some((last, to))) = (moves.front(), moves.back()) else {
            return 0.;
        };
        let took = last.saturating_duration_since(*first).as_secs_f32() * 1000.;
        if took <= 0. || now.saturating_duration_since(*last) > AT_REST {
            return 0.;
        }
        f32::from(*to - *from) / took
    }

    /// Takes one step of a finger's pan, answering whether it was the sheet's and whether it
    /// puts the sheet away. `scrolls_up` is whether what the pan began on scrolls up.
    fn pan(
        &mut self,
        event: &ScrollEvent,
        now: Instant,
        scrolls_up: impl FnOnce() -> bool,
    ) -> Panned {
        let delta = event.delta.pixel_delta(px(16.));
        if event.touch_phase == TouchPhase::Started {
            self.finger = Finger::Away;
        }
        if matches!(self.finger, Finger::Away) {
            if delta == Point::default() {
                return Panned::Elsewhere;
            }
            let pulls = delta.y > px(0.) && delta.y > delta.x.abs() && !scrolls_up();
            self.finger = if pulls {
                self.left_at = px(0.);
                Finger::Pulling {
                    pulled: px(0.),
                    moves: VecDeque::new(),
                }
            } else {
                Finger::Elsewhere
            };
        }
        let Finger::Pulling { pulled, moves } = &mut self.finger else {
            return Panned::Elsewhere;
        };
        match event.touch_phase {
            TouchPhase::Started | TouchPhase::Moved => {
                *pulled = (*pulled + delta.y).clamp(px(0.), self.height);
                moves.push_back((now, *pulled));
                while moves
                    .front()
                    .is_some_and(|(at, _)| now.saturating_duration_since(*at) > THROW_WINDOW)
                {
                    moves.pop_front();
                }
                Panned::Sheet
            }
            TouchPhase::Ended => {
                let speed = Self::speed(moves, now);
                let away = speed > THROW || (speed >= -THROW && *pulled * 2. >= self.height);
                let pulled = *pulled;
                self.finger = Finger::Elsewhere;
                if away {
                    self.left_at = pulled;
                    Panned::Away
                } else {
                    Panned::Returned
                }
            }
            TouchPhase::Cancelled => {
                self.finger = Finger::Elsewhere;
                Panned::Returned
            }
        }
    }
}

/// Whose a step of a finger's pan was.
#[derive(Debug, PartialEq, Eq)]
enum Panned {
    /// What the sheet holds.
    Elsewhere,
    Sheet,
    /// The sheet's, let go to settle back in place.
    Returned,
    /// The sheet's, which it puts away.
    Away,
}

impl Dialog {
    /// Aspen fork: shows the dialog as a sheet across the bottom of the window, as tall as what
    /// it holds up to most of the window, with a handle in place of its title, which still names
    /// it for assistive technology, and no X. A pull down puts it away, as do a press above it,
    /// Escape, and the platform's back gesture. Focus starts on the sheet rather than on its
    /// first control. Its footer, header, width, and margins say nothing of a sheet.
    pub fn bottom_sheet(mut self) -> Self {
        self.props.bottom_sheet.get_or_insert_default();
        self
    }

    /// Aspen fork: for a [`Self::bottom_sheet`] holding something that scrolls by itself:
    /// whether what is at a place in the window can still scroll up, so a pull down there
    /// scrolls it. What the sheet scrolls itself it knows of.
    pub fn bottom_sheet_scrolls_up(
        mut self,
        scrolls_up: impl Fn(Point<Pixels>, &App) -> bool + 'static,
    ) -> Self {
        self.props
            .bottom_sheet
            .get_or_insert_default()
            .scrolls_up = Some(Rc::new(scrolls_up));
        self
    }

    /// The sheet's slide, its surface, and the darkened window behind it.
    pub(super) fn render_bottom_sheet(
        mut self,
        sheet: BottomSheetProps,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let layer_ix = self.layer_ix;
        let closing = self.motion.is_some_and(|motion| motion.closing);
        let visibility = self
            .motion
            .map_or(1., |motion| motion.visibility.clamp(0., 1.));
        let reduced = cx
            .try_global::<gpui_base::SystemReducedMotion>()
            .is_some_and(|reduced| reduced.0);
        let topmost = !closing && self.is_topmost(window, cx);

        let pull = window
            .use_keyed_state("bottom-sheet-pull", cx, |_, _| {
                Rc::new(RefCell::new(Pull::default()))
            })
            .read(cx)
            .clone();
        let pulled = pull
            .borrow()
            .sample(closing, Sheet::motion_transition(cx), window, cx);
        let height = pull.borrow().height;
        let shown = if height > px(0.) {
            visibility * (1. - pulled / height).clamp(0., 1.)
        } else {
            visibility
        };

        let insets = crate::window_border::window_safe_insets(window);
        let paddings = crate::window_border::overlay_paddings(window, cx);
        let window_size = window.viewport_size();
        let view = window_size
            - gpui::size(
                paddings.left + paddings.right,
                paddings.top + paddings.bottom,
            );
        // The room it may take, over what it keeps clear of beneath it.
        let room = (window_size.height - paddings.top.max(insets.top) - insets.bottom).max(px(0.));
        let max_height = room * MOST_OF_ROOM + insets.bottom;
        let scroll = pull.borrow().scroll.clone();

        let surface = v_flex()
            .id("surface")
            .test_support()
            .debug_selector(move || format!("dialog-{layer_ix}"))
            .w_full()
            .max_h(max_height)
            .pl(insets.left)
            .pr(insets.right)
            .pb(insets.bottom)
            .bg(cx.theme().tokens.background)
            .border_t_1()
            .border_color(cx.theme().border)
            .rounded_t(px(12.))
            .shadow_xl()
            .refine_style(&self.style)
            .when(!closing, |this| this.occlude())
            .child(
                div().flex().flex_none().justify_center().pt_2().pb_1().child(
                    div()
                        .debug_selector(|| "bottom-sheet-handle".into())
                        .w(px(40.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(cx.forced_highlight().unwrap_or(cx.theme().border)),
                ),
            )
            .child(
                v_flex()
                    .id("bottom-sheet-body")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .pb_2()
                    .children(std::mem::take(&mut self.children)),
            )
            // Faded in place where the device reduces motion, and slid otherwise.
            .when(reduced, |this| this.opacity(visibility))
            .text_selection_scope(self.selection_scope);

        let own_scroll = scroll;
        let surface = BottomSheetSurface {
            child: surface.into_any_element(),
            slid: if reduced { 0. } else { 1. - visibility },
            pulled,
            pull,
            topmost,
            dismissable: self.props.keyboard,
            focus: self.focus_handle.clone(),
            scrolls_up: Rc::new(move |position, cx| {
                (own_scroll.bounds().contains(&position) && own_scroll.offset().y < px(-1.))
                    || sheet
                        .scrolls_up
                        .as_ref()
                        .is_some_and(|scrolls_up| scrolls_up(position, cx))
            }),
        };

        let dim = self.props.overlay_beneath.max(shown);
        let paint_overlay = self.props.overlay_visible;
        let host = self.host(topmost, closing, window, cx);
        anchored()
            .position(point(paddings.left, paddings.top))
            .child(
                div()
                    .id("dialog")
                    .test_support()
                    .w(view.width)
                    .h(view.height)
                    .when(!closing, |this| this.occlude())
                    .when(paint_overlay, |this| {
                        this.child(
                            div()
                                .absolute()
                                .inset_0()
                                .bg(overlay_color(true, cx).opacity(dim)),
                        )
                    })
                    .child(
                        host.popup(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .child(surface),
                        ),
                    ),
            )
            .into_any_element()
    }
}

/// A sheet's surface, moved down from where it rests by how far it has yet to slide and how far
/// a finger has pulled it, and what listens for the finger and the platform's back gesture.
struct BottomSheetSurface {
    child: AnyElement,
    /// How much of what is left of it is out of the window, from 0 to 1.
    slid: f32,
    pulled: Pixels,
    pull: Rc<RefCell<Pull>>,
    topmost: bool,
    /// Whether Escape, and so a pull and the back gesture, put it away.
    dismissable: bool,
    focus: FocusHandle,
    scrolls_up: ScrollsUp,
}

impl Element for BottomSheetSurface {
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
        let height = bounds.size.height;
        self.pull.borrow_mut().height = height;
        let down = self.pulled + (height - self.pulled).max(px(0.)) * self.slid;
        window.with_element_offset(point(px(0.), down), |window| {
            self.child.prepaint(window, cx)
        });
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
        if self.topmost && self.dismissable {
            // Captured before the sheet's content, which would scroll by the same pan.
            let pull = self.pull.clone();
            let focus = self.focus.clone();
            let scrolls_up = self.scrolls_up.clone();
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || event.source != ScrollSource::Touch {
                    return;
                }
                let now = cx.background_executor().now();
                let panned = pull
                    .borrow_mut()
                    .pan(event, now, || scrolls_up(event.position, cx));
                match panned {
                    Panned::Elsewhere => return,
                    Panned::Sheet => {}
                    Panned::Returned => window.stop_touch_momentum(),
                    Panned::Away => {
                        window.stop_touch_momentum();
                        focus.dispatch_action(&Cancel, window, cx);
                    }
                }
                cx.stop_propagation();
                window.refresh();
            });
            let focus = self.focus.clone();
            window.on_mouse_event(move |event: &BackGestureEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                window.prevent_default();
                cx.stop_propagation();
                match event.phase {
                    BackGesturePhase::Committed => focus.dispatch_action(&Cancel, window, cx),
                    BackGesturePhase::Started
                    | BackGesturePhase::Progressed
                    | BackGesturePhase::Cancelled => {}
                }
            });
        }
        self.child.paint(window, cx);
    }
}
