//! The call as pages swiped between where one pane fills the window (`PagedCall` in
//! `VoiceScreen.tsx`), which [`screen`](super::screen) fills: each shared screen a page of its
//! own, then the people [`TILES_PER_PAGE`] to a page. A page is never half shown and nothing on
//! it moves but between pages, so a picture looked at stays still. A finger drags the pages and,
//! let go of, they go to the page it threw them to, or the nearest (`touch::swipe_lands`); the
//! arrow keys, Home and End, and a sideways wheel or trackpad turn them too. Only the page shown
//! and its neighbours are drawn, so a swipe lands on a page already drawn. Under them, a dot for
//! each page, the one shown filled, and a status saying which it is, which a screen reader reads.

use crate::layout::toward_end;
use crate::motion::{self, Motion, Token};
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::touch::{self, Landing, rubber_band};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use web_time::{Duration, Instant};

/// The most tiles a page of people holds: a grid of two by two.
pub const TILES_PER_PAGE: usize = 4;

/// How long a sideways wheel or trackpad must rest before it turns another page, so that one
/// gesture, which goes on coasting after the fingers lift, turns one.
const WHEEL_REST: Duration = Duration::from_millis(300);

/// How far a sideways wheel or trackpad goes, in a fraction of a page's width, to turn it.
const WHEEL_TURNS: f64 = 0.25;

/// The pages, each a page's contents, and what is said under them, above the dots.
#[derive(IntoElement)]
pub struct Pages {
    pages: Vec<AnyElement>,
    below: Option<AnyElement>,
}

impl Pages {
    pub fn new(pages: Vec<AnyElement>, below: Option<AnyElement>) -> Pages {
        Pages { pages, below }
    }
}

/// Which page shows, and how it is moving.
struct Paging {
    page: usize,
    focus: FocusHandle,
    /// Where the pages were laid out, as the last frame left them.
    bounds: Bounds<Pixels>,
    /// Each finger on the window and where it is, first down first.
    fingers: Vec<(TouchId, Point<Pixels>)>,
    slide: Slide,
    wheel: Wheel,
}

/// A sideways wheel or trackpad over the pages.
#[derive(Default)]
struct Wheel {
    /// How far it has gone in this gesture, along the inline axis as a finger's travel is.
    gone: f64,
    /// Whether this gesture has turned its page.
    turned: bool,
    last: Option<Instant>,
}

/// How far the pages are from their places, along the inline axis, positive toward its end,
/// where the page before comes into view.
enum Slide {
    Still,
    Held {
        finger: TouchId,
        moves: touch::Swipe,
        began: Instant,
        travel: f64,
    },
    /// Easing into their places from this far off, since then.
    Easing(f64, Instant),
}

impl Paging {
    fn width(&self) -> f64 {
        self.bounds.size.width.into()
    }

    fn travel(&self, cx: &App) -> f64 {
        match self.slide {
            Slide::Still => 0.,
            Slide::Held { travel, .. } => travel,
            Slide::Easing(from, since) => motion::easing(since, Token::Slow, cx)
                .map_or(0., |eased| from * (1. - f64::from(eased))),
        }
    }

    /// Shows page `to` of `count`, sliding to it from where the pages are drawn now.
    fn go(&mut self, to: usize, count: usize, cx: &App) {
        let to = to.min(count.saturating_sub(1));
        let travel = self.travel(cx);
        // Where the pages are drawn now, measured from the place of the page shown next.
        let from = travel + (to as f64 - self.page as f64) * self.width();
        self.page = to;
        self.slide = if from == 0. || !Motion::of(cx).travels() {
            Slide::Still
        } else {
            Slide::Easing(from, cx.background_executor().now())
        };
    }

    /// Whether `event`, a pan beginning over the pages, is a swipe of the one finger down toward a
    /// page that is there; the pages then follow it.
    fn take(&mut self, event: &ScrollEvent, count: usize, window: &Window) -> bool {
        let &[(finger, at)] = self.fingers.as_slice() else {
            return false;
        };
        // A touch's pan is placed where the touch began.
        let moved = at - event.position;
        if !touch::swipes(f32::from(moved.x).into(), f32::from(moved.y).into()) {
            return false;
        }
        let moves = touch::Swipe::new(event.position.x.into(), toward_end());
        let travel = moves.travel(at.x.into());
        let toward_a_page = if travel > 0. {
            self.page > 0
        } else {
            self.page + 1 < count
        };
        if toward_a_page {
            self.slide = Slide::Held {
                finger,
                moves,
                began: window.touch_time(),
                travel,
            };
        }
        toward_a_page
    }

    fn touched(&mut self, event: &TouchEvent, count: usize, window: &mut Window, cx: &App) {
        let held = match &self.slide {
            Slide::Held { finger, .. } => Some(*finger),
            Slide::Still | Slide::Easing(..) => None,
        };
        match event.phase {
            TouchPhase::Started => {
                self.fingers.push((event.id, event.position));
                // A second finger breaks the swipe off.
                if held.is_some() {
                    self.go(self.page, count, cx);
                }
            }
            TouchPhase::Moved => {
                for (finger, at) in &mut self.fingers {
                    if *finger == event.id {
                        *at = event.position;
                    }
                }
                if held == Some(event.id)
                    && let Slide::Held {
                        moves,
                        began,
                        travel,
                        ..
                    } = &mut self.slide
                {
                    window.prevent_default();
                    let x = event.position.x.into();
                    *travel = moves.travel(x);
                    moves.moved(x, elapsed(*began, window));
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.fingers.retain(|(finger, _)| *finger != event.id);
                if held != Some(event.id) {
                    return;
                }
                window.prevent_default();
                let Slide::Held {
                    moves,
                    began,
                    travel,
                    ..
                } = &self.slide
                else {
                    return;
                };
                let landing = if event.phase == TouchPhase::Cancelled {
                    Landing::Stays
                } else {
                    touch::swipe_lands(
                        *travel,
                        moves.velocity(elapsed(*began, window)),
                        self.width(),
                        self.page > 0,
                        self.page + 1 < count,
                    )
                };
                let to = match landing {
                    Landing::Previous => self.page.saturating_sub(1),
                    Landing::Stays => self.page,
                    Landing::Next => self.page + 1,
                };
                self.go(to, count, cx);
            }
        }
    }

    /// A wheel or trackpad scrolled over the pages; one that goes sideways turns them, a page a
    /// gesture. Answers whether it was the pages'.
    fn wheeled(&mut self, event: &ScrollEvent, count: usize, window: &Window, cx: &App) -> bool {
        let delta = event.delta.pixel_delta(window.line_height());
        if delta.x.abs() <= delta.y.abs() {
            return false;
        }
        // Heard late, behind a frame, the scrolls of one gesture still came one upon the other.
        let now = window.scroll_time();
        let width = self.width();
        let wheel = &mut self.wheel;
        if wheel
            .last
            .is_none_or(|last| now.saturating_duration_since(last) >= WHEEL_REST)
        {
            *wheel = Wheel::default();
        }
        wheel.last = Some(now);
        if wheel.turned {
            return true;
        }
        // As a finger's travel: a wheel moving the pages toward the inline end brings the page
        // before into view.
        wheel.gone += f64::from(f32::from(delta.x)) * toward_end();
        let turns = match event.delta {
            ScrollDelta::Lines(_) => true,
            ScrollDelta::Pixels(_) => wheel.gone.abs() >= width * WHEEL_TURNS,
        };
        if !turns {
            return true;
        }
        wheel.turned = true;
        let to = if wheel.gone > 0. {
            self.page.saturating_sub(1)
        } else {
            self.page + 1
        };
        self.go(to, count, cx);
        true
    }
}

/// Milliseconds from `began` to the touch being heard.
fn elapsed(began: Instant, window: &Window) -> f64 {
    window
        .touch_time()
        .saturating_duration_since(began)
        .as_secs_f64()
        * 1000.
}

impl RenderOnce for Pages {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let count = self.pages.len();
        let state = window.use_keyed_state("voice-pages", cx, |_, cx| Paging {
            page: 0,
            focus: cx.focus_handle().tab_index(0).tab_stop(true),
            bounds: Bounds::default(),
            fingers: Vec::new(),
            slide: Slide::Still,
            wheel: Wheel::default(),
        });
        let (page, travel, focus, width) = state.update(cx, |paging, cx| {
            // A page that has gone (its screen no longer shared, its people left) leaves the last.
            paging.page = paging.page.min(count.saturating_sub(1));
            if let Slide::Easing(_, since) = paging.slide
                && motion::easing(since, Token::Slow, cx).is_none()
            {
                paging.slide = Slide::Still;
            }
            (
                paging.page,
                paging.travel(cx),
                paging.focus.clone(),
                paging.width(),
            )
        });
        if matches!(state.read(cx).slide, Slide::Easing(..)) {
            window.request_animation_frame();
        }
        let tokens = cx.tokens();
        let end = toward_end();
        // Pulled past the first page or the last, the pages give less and less.
        let past_an_end = (travel > 0. && page == 0) || (travel < 0. && page + 1 == count);
        let shown = if past_an_end {
            rubber_band(travel, width)
        } else {
            travel
        };
        let drawn = self
            .pages
            .into_iter()
            .enumerate()
            .filter(|(at, _)| at.abs_diff(page) <= 1)
            .map(|(at, contents)| {
                let along = (at as f64 - page as f64) * end;
                div()
                    .id(("voice-page", at))
                    .role(Role::ListItem)
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w_full()
                    .left(relative(along as f32))
                    .p_3()
                    .child(contents)
                    .test_support()
            });
        let measuring = state.clone();
        let fingers = state.clone();
        let wheeled = state.clone();
        let keyed = state.clone();
        let pages = div()
            .id("voice-pages")
            .role(Role::List)
            .aria_label(tr::voice::call_pages())
            .track_focus(&focus)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .border_2()
            .border_color(transparent_black())
            .focus_visible(|style| style.border_color(tokens.accent))
            .on_scroll(move |event, window, cx| {
                let taken = wheeled.update(cx, |paging, cx| {
                    if event.source != ScrollSource::Touch {
                        return paging.wheeled(event, count, window, cx);
                    }
                    event.touch_phase == TouchPhase::Started && paging.take(event, count, window)
                });
                if taken {
                    // Neither a scroller around the pages nor the member drawer's swipe has it.
                    window.prevent_default();
                    cx.stop_propagation();
                    wheeled.update(cx, |_, cx| cx.notify());
                }
            })
            .on_key_down(move |event, _, cx| {
                let to = match event.keystroke.key.as_str() {
                    "left" | "right" => {
                        // The arrow toward the inline end shows the next page.
                        let toward = if event.keystroke.key == "right" {
                            1.
                        } else {
                            -1.
                        };
                        if toward * end > 0. {
                            page + 1
                        } else if page > 0 {
                            page - 1
                        } else {
                            return;
                        }
                    }
                    "home" => 0,
                    "end" => count.saturating_sub(1),
                    _ => return,
                };
                cx.stop_propagation();
                keyed.update(cx, |paging, cx| {
                    paging.go(to, count, cx);
                    cx.notify();
                });
            })
            .child(
                canvas(
                    move |bounds, _, cx| {
                        measuring.update(cx, |paging, _| paging.bounds = bounds);
                    },
                    move |_, (), window, _| {
                        window.on_mouse_event(move |event: &TouchEvent, phase, window, cx| {
                            if phase.capture() {
                                fingers.update(cx, |paging, cx| {
                                    let held = matches!(paging.slide, Slide::Held { .. });
                                    paging.touched(event, count, window, cx);
                                    if held || matches!(paging.slide, Slide::Held { .. }) {
                                        cx.notify();
                                    }
                                });
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w_full()
                    .left(px((shown * end) as f32))
                    .children(drawn),
            )
            .test_support();
        let dots = (count > 1).then(|| {
            h_flex()
                .flex_row_dir(cx)
                .id("voice-page-dots")
                .justify_center()
                .gap(px(6.))
                .pb_2()
                .child(
                    div()
                        .id("voice-page-status")
                        .role(Role::Status)
                        .absolute()
                        .size_0()
                        .overflow_hidden()
                        .aria_label(tr::voice::call_page(page as u64 + 1, count as u64))
                        .test_support(),
                )
                .children((0..count).map(|at| {
                    div().size(px(6.)).rounded_full().bg(if at == page {
                        tokens.ink
                    } else {
                        tokens.ink_faint
                    })
                }))
        });
        v_flex()
            .flex_1()
            .min_h_0()
            .child(pages)
            .children(self.below)
            .children(dots)
    }
}

#[cfg(test)]
mod tests {
    use super::Pages;
    use crate::theme::{self, Choices};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        Context, Empty, IntoElement, Modifiers, ParentElement as _, Pixels, Point, Render,
        ScrollDelta, ScrollEvent, ScrollSource, Styled as _, TestAppContext, TouchPhase,
        VisualTestContext, Window, WindowAppearance, div, point, px, size,
    };
    use std::time::Duration;

    const PAGES: usize = 6;
    const MIDDLE: Point<Pixels> = point(px(200.), px(400.));

    struct Paged;

    impl Render for Paged {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let pages = (0..PAGES).map(|_| Empty.into_any_element()).collect();
            div().size_full().flex().child(Pages::new(pages, None))
        }
    }

    fn paged(cx: &mut TestAppContext) -> &mut VisualTestContext {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            theme::apply(Choices::default(), WindowAppearance::Light, cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| Paged);
        cx.simulate_resize(size(px(400.), px(800.)));
        cx.run_until_parked();
        cx
    }

    /// A trackpad moved sideways toward the next page, `waited` before it is heard.
    fn wheel(by: f32, waited: Duration, cx: &VisualTestContext) {
        cx.simulate_input_delay(waited);
        let mut cx = cx.clone();
        cx.simulate_event(ScrollEvent {
            position: MIDDLE,
            delta: ScrollDelta::Pixels(point(px(-by), px(0.))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
    }

    /// The page shown, from 0.
    fn shown(cx: &mut VisualTestContext) -> usize {
        cx.update(|window, cx| {
            window.render_frame(cx);
            (0..PAGES)
                .find(|page| {
                    window
                        .try_find(("voice-page", *page))
                        .is_some_and(|page| page.bounds().contains(&MIDDLE))
                })
                .expect("a page in its place")
        })
    }

    /// One gesture turns one page however long the app was kept from hearing part of it, and one
    /// made after the wheel rested turns another though the two are heard at once.
    #[gpui_kit::test]
    fn a_wheel_is_judged_by_when_it_turned(cx: &mut TestAppContext) {
        const APART: Duration = Duration::from_millis(16);
        let cx = paged(cx);
        assert_eq!(shown(cx), 0);
        for _ in 0..4 {
            cx.executor().advance_clock(APART);
            wheel(60., Duration::ZERO, cx);
        }
        assert_eq!(shown(cx), 1);
        // The gesture goes on, all of it heard half a second after the last.
        cx.executor().advance_clock(APART * 31);
        for late in (0..=30).rev() {
            wheel(60., APART * late, cx);
        }
        assert_eq!(shown(cx), 1, "one gesture turned more than a page");

        cx.executor().advance_clock(Duration::from_secs(1));
        wheel(120., Duration::from_millis(400), cx);
        assert_eq!(shown(cx), 2);
        wheel(120., Duration::ZERO, cx);
        assert_eq!(shown(cx), 3, "two gestures heard at once turned one page");

        // Too little to turn a page before the wait, enough with what is heard after it.
        cx.executor().advance_clock(Duration::from_secs(1));
        wheel(60., Duration::ZERO, cx);
        assert_eq!(shown(cx), 3);
        cx.executor().advance_clock(Duration::from_millis(400));
        wheel(60., Duration::from_millis(384), cx);
        assert_eq!(shown(cx), 4);
    }
}
