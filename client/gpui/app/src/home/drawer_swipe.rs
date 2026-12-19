//! The member drawer under a finger (`Drawer.tsx`'s `useSwipe`): a finger moving toward the inline
//! start across the channel draws it out from the end, and one moving back across it, or across
//! what it darkens, puts it away. It follows the finger, and once let go of goes as it was thrown,
//! or whichever way it is more than half. A finger that moved mostly up or down, or over a region
//! that scrolls sideways and has room left to, is theirs; a second finger breaks the swipe off.

use super::Home;
use super::members::{drawer_width, large_window};
use aspen_client_core::i18n::{self, Direction};
use aspen_client_core::touch::{self, VelocityTracker};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    App, Context, Entity, IntoElement, Pixels, Point, ScrollEvent, ScrollSource, Styled as _,
    TouchEvent, TouchId, TouchPhase, Window, canvas,
};
use web_time::Instant;

/// The fingers on the window, and the swipe one of them makes of the drawer.
#[derive(Default)]
pub(super) struct DrawerSwipe {
    /// Where each is, first down first.
    fingers: Vec<(TouchId, Point<Pixels>)>,
    swipe: Option<Swipe>,
}

struct Swipe {
    finger: TouchId,
    /// Where the finger touched.
    from: Point<Pixels>,
    /// Whether it draws the drawer out, rather than puts it away.
    draws_out: bool,
    began: Instant,
    tracker: VelocityTracker,
}

impl Swipe {
    /// Milliseconds from when it began to the touch being heard.
    fn elapsed(&self, window: &Window) -> f64 {
        let now = window.touch_time();
        now.saturating_duration_since(self.began).as_secs_f64() * 1000.
    }

    /// How far the finger has gone along the inline axis, positive toward the end.
    fn travel(&self, at: Point<Pixels>) -> f64 {
        f64::from(f32::from(at.x - self.from.x)) * toward_end()
    }

    /// How much of the drawer is out (0 to 1) under a finger gone `travel`.
    fn shown(&self, travel: f64, width: Pixels) -> f64 {
        let share = travel / f64::from(f32::from(width));
        if self.draws_out {
            (-share).clamp(0., 1.)
        } else {
            (1. - share).clamp(0., 1.)
        }
    }
}

/// 1 where the inline end is the right, -1 where it is the left.
fn toward_end() -> f64 {
    match i18n::shown().direction {
        Direction::LeftToRight => 1.,
        Direction::RightToLeft => -1.,
    }
}

impl Home {
    /// What follows the fingers on the window, drawn over nothing.
    pub(super) fn finger_listener(home: Entity<Self>) -> impl IntoElement {
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &TouchEvent, phase, window, cx| {
                    if phase.capture() {
                        home.update(cx, |home, cx| home.finger_moved(event, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// A pan has begun over the channel, which draws the drawer out where it swipes toward the
    /// inline start.
    pub(super) fn swiped_channel(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if large_window(window) || self.channel.is_none() || self.members_drawer.is_some() {
            return;
        }
        if let Some(community) = self.member_community()
            && self.take_swipe(event, true, window)
        {
            window.prevent_default();
            self.open_members_drawer(community, window, cx);
            self.hold_drawer(window, cx);
            cx.notify();
        }
    }

    /// A pan has begun over the drawer or what it darkens, which puts it away where it swipes
    /// toward the inline end.
    pub(super) fn swiped_drawer(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut App) {
        if self.members_drawer.is_some() && self.take_swipe(event, false, window) {
            window.prevent_default();
            self.hold_drawer(window, cx);
        }
    }

    /// Whether `event` begins a swipe of the one finger down that the drawer takes.
    fn take_swipe(&mut self, event: &ScrollEvent, draws_out: bool, window: &Window) -> bool {
        if event.source != ScrollSource::Touch || event.touch_phase != TouchPhase::Started {
            return false;
        }
        let &[(finger, at)] = self.drawer_swipe.fingers.as_slice() else {
            return false;
        };
        // A touch's pan is placed where the touch began.
        let moved = at - event.position;
        let swipe = Swipe {
            finger,
            from: event.position,
            draws_out,
            began: window.touch_time(),
            tracker: VelocityTracker::default(),
        };
        let takes = touch::swipes(f32::from(moved.x).into(), f32::from(moved.y).into())
            && (swipe.travel(at) < 0.) == draws_out;
        if takes {
            self.drawer_swipe.swipe = Some(swipe);
        }
        takes
    }

    /// Draws the drawer where the finger has it.
    fn hold_drawer(&mut self, window: &mut Window, cx: &mut App) {
        let DrawerSwipe { fingers, swipe } = &mut self.drawer_swipe;
        let Some(swipe) = swipe else {
            return;
        };
        let Some((_, at)) = fingers.iter().find(|(finger, _)| *finger == swipe.finger) else {
            return;
        };
        let travel = swipe.travel(*at);
        let now = swipe.elapsed(window);
        swipe.tracker.add(travel, now);
        let shown = swipe.shown(travel, drawer_width(window));
        window.hold_sheet(shown as f32, cx);
    }

    fn finger_moved(&mut self, event: &TouchEvent, window: &mut Window, cx: &mut Context<Self>) {
        let fingers = &mut self.drawer_swipe.fingers;
        let held = self
            .drawer_swipe
            .swipe
            .as_ref()
            .is_some_and(|swipe| swipe.finger == event.id);
        match event.phase {
            TouchPhase::Started => {
                fingers.push((event.id, event.position));
                if let Some(swipe) = self.drawer_swipe.swipe.take() {
                    self.settle_drawer(!swipe.draws_out, window, cx);
                }
            }
            TouchPhase::Moved => {
                for (finger, at) in fingers {
                    if *finger == event.id {
                        *at = event.position;
                    }
                }
                if held {
                    window.prevent_default();
                    self.hold_drawer(window, cx);
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                fingers.retain(|(finger, _)| *finger != event.id);
                if !held {
                    return;
                }
                let Some(swipe) = self.drawer_swipe.swipe.take() else {
                    return;
                };
                window.prevent_default();
                let opens = if event.phase == TouchPhase::Cancelled {
                    !swipe.draws_out
                } else {
                    let shown = swipe.shown(swipe.travel(event.position), drawer_width(window));
                    let velocity = swipe.tracker.velocity(swipe.elapsed(window));
                    touch::drawer_opens(shown, -velocity)
                };
                self.settle_drawer(opens, window, cx);
            }
        }
    }

    /// The finger has let go of the drawer, which goes the rest of the way out or away.
    fn settle_drawer(&mut self, opens: bool, window: &mut Window, cx: &mut Context<Self>) {
        if opens {
            window.release_sheet(cx);
        } else {
            self.members_drawer = None;
            window.close_sheet(cx);
            cx.notify();
        }
    }
}
