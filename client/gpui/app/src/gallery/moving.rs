//! The gallery's pictures under fingers (`ImageGallery.tsx` with `useSwipe` and
//! `useGalleryZoom`): they follow one that swipes, the neighbours drawn beside the current one,
//! and when it lifts they go the way it was thrown, or, if it had come to rest, to whichever is
//! more than halfway in; pulled past the first or the last they give a little and spring back.
//! What the fingers do to the current picture is `core::gallery_fingers`'s to say.

use super::Gallery;
use crate::layout::{touch_only, toward_end};
use crate::motion::{Motion, Token, ease_out};
use crate::sideways::room_toward;
use aspen_client_core::gallery_fingers::{Act, Fingers, Scene, Under};
use aspen_client_core::gallery_zoom::{self, FIT, Frame, View};
use aspen_client_core::touch::{self, COASTING_STOPS, Landing, rubber_band, swipe_lands};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use web_time::Instant;

/// A picture as the stage places it.
#[derive(Clone, Copy)]
pub(super) struct Placed {
    /// The room it takes, fitted to the stage.
    pub room: Size<Pixels>,
    /// Its original's size, where it may be zoomed: not while it is covered or on its way.
    pub natural: Option<(u32, u32)>,
}

/// Where the pictures are.
#[derive(Clone, Copy, Debug, Default)]
enum Slide {
    /// Each in its place.
    #[default]
    Still,
    /// This far along the inline axis from their places, under a finger.
    Held(f64),
    /// Easing into their places from this far off, since then.
    Easing(f64, Instant),
}

/// How a zoomed or held picture is drawn.
#[derive(Clone, Copy, Debug)]
enum Zoom {
    Held(View),
    Easing {
        from: View,
        to: View,
        since: Instant,
    },
    /// Thrown, going on at this many pixels a millisecond.
    Coasting {
        view: View,
        velocity: gallery_zoom::Point,
        at: Instant,
    },
}

#[derive(Default)]
pub(super) struct Moving {
    fingers: Fingers,
    /// Where a finger last was, which a pan's beginning is judged by.
    touched: Point<Pixels>,
    slide: Slide,
    /// How far the pictures were from their places when the finger took them.
    slid_from: f64,
    /// The picture zoomed or held, which keeps its zoom while it slides away.
    zoom: Option<(usize, Zoom)>,
    /// The stage, and the current picture on it, as last laid out.
    stage: Option<(Bounds<Pixels>, Placed)>,
    /// What touches' times are measured from.
    since: Option<Instant>,
    pub thumbnails: ScrollHandle,
}

fn along(point: Point<Pixels>) -> gallery_zoom::Point {
    gallery_zoom::Point {
        x: point.x.into(),
        y: point.y.into(),
    }
}

fn span(size: Size<Pixels>) -> gallery_zoom::Size {
    gallery_zoom::Size {
        width: size.width.into(),
        height: size.height.into(),
    }
}

/// How far through `token` a motion begun at `since` is by `now`, eased; `None` once it is over.
fn eased(since: Instant, token: Token, now: Instant, cx: &App) -> Option<f64> {
    let whole = Motion::of(cx).duration(token);
    let gone = now.saturating_duration_since(since);
    (gone < whole).then(|| ease_out(gone.div_duration_f32(whole)).into())
}

impl Zoom {
    fn view(self, now: Instant, cx: &App) -> View {
        match self {
            Zoom::Held(view) | Zoom::Coasting { view, .. } => view,
            Zoom::Easing { from, to, since } => {
                eased(since, Token::Base, now, cx).map_or(to, |share| from.toward(to, share))
            }
        }
    }
}

impl Moving {
    /// Puts the pictures in their places, fitted.
    pub fn settle(&mut self) {
        self.slide = Slide::Still;
        self.zoom = None;
    }

    /// Whether the picture at `index` is zoomed, or held by fingers.
    pub fn zoomed(&self, index: usize) -> bool {
        self.zoom.is_some_and(|(zoomed, _)| zoomed == index)
    }

    /// How many times its fitted size the picture at `index` is drawn, or is on its way to.
    pub fn magnified(&self, index: usize) -> f32 {
        let scale = match self.zoom {
            Some((zoomed, Zoom::Held(view) | Zoom::Coasting { view, .. })) if zoomed == index => {
                view.scale
            }
            Some((zoomed, Zoom::Easing { to, .. })) if zoomed == index => to.scale,
            Some(_) | None => 1.,
        };
        scale.max(1.) as f32
    }

    /// How far the pictures are from their places now, positive toward the inline end.
    fn travel(&self, now: Instant, cx: &App) -> f64 {
        match self.slide {
            Slide::Still => 0.,
            Slide::Held(travel) => travel,
            Slide::Easing(from, since) => {
                eased(since, Token::Slow, now, cx).map_or(0., |share| from * (1. - share))
            }
        }
    }

    /// Brings what moves by itself up to this frame, and asks for another while any does.
    pub fn advance(&mut self, index: usize, window: &mut Window, cx: &App) {
        let now = cx.background_executor().now();
        if let Slide::Easing(_, since) = self.slide
            && eased(since, Token::Slow, now, cx).is_none()
        {
            self.slide = Slide::Still;
        }
        if let Some((_, zoom)) = &mut self.zoom {
            match *zoom {
                Zoom::Held(_) => {}
                Zoom::Easing { to, since, .. } => {
                    if eased(since, Token::Base, now, cx).is_none() {
                        *zoom = Zoom::Held(to);
                    }
                }
                Zoom::Coasting { view, velocity, at } => {
                    if let Some(frame) = self.stage.and_then(|(stage, placed)| frame(stage, placed))
                    {
                        let gone = now.saturating_duration_since(at).as_secs_f64() * 1000.;
                        let (view, velocity) = frame.coasted(view, velocity, gone);
                        *zoom = if velocity.length() < COASTING_STOPS {
                            Zoom::Held(view)
                        } else {
                            Zoom::Coasting {
                                view,
                                velocity,
                                at: now,
                            }
                        };
                    }
                }
            }
        }
        let held = self.fingers.holding();
        self.zoom = self.zoom.filter(|(zoomed, zoom)| {
            let fits = matches!(zoom, Zoom::Held(view) if view.looks_like(FIT));
            let gone = *zoomed != index && matches!(self.slide, Slide::Still);
            !gone && (held || !fits)
        });
        let easing = matches!(self.slide, Slide::Easing(..));
        let moves = matches!(
            self.zoom,
            Some((_, Zoom::Easing { .. } | Zoom::Coasting { .. }))
        );
        if easing || moves {
            window.request_animation_frame();
        }
    }
}

/// What `placed` is zoomed within on `stage`, where it may be.
fn frame(stage: Bounds<Pixels>, placed: Placed) -> Option<Frame> {
    let (width, height) = placed.natural?;
    Some(Frame {
        stage: span(stage.size),
        fitted: span(placed.room),
        natural: gallery_zoom::Size {
            width: width.into(),
            height: height.into(),
        },
    })
}

impl Gallery {
    /// What follows the fingers on the gallery, drawn over nothing. Controls are over it and take
    /// the pointer, so a finger it does not feel is on one.
    pub(super) fn finger_listener(gallery: Entity<Self>) -> impl IntoElement {
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |event: &TouchEvent, phase, window, cx| {
                    if phase.capture() {
                        let free = hitbox.is_hovered_at(event.position, window);
                        gallery.update(cx, |gallery, cx| gallery.touched(event, free, window, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// Every picture drawn, placed for `stage`: the current one, and, while they slide, its
    /// neighbours, as far apart as the gallery is wide, so that each waits outside it however far
    /// a zoomed picture spreads.
    pub(super) fn pictures(
        &mut self,
        stage: Bounds<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let now = cx.background_executor().now();
        let pitch = f64::from(window.viewport_size().width);
        let travel = self.moving.travel(now, cx);
        let sliding = !matches!(self.moving.slide, Slide::Still);
        // They are read while the reader looks at this one, so a finger draws in a picture rather
        // than a wait for one.
        let beside = sliding || touch_only() || self.moving.since.is_some();
        let first = self.index.saturating_sub(usize::from(beside));
        let last = self.index + usize::from(beside);
        let mut drawn = Vec::new();
        for index in first..=last {
            let current = index == self.index;
            let Some((picture, placed)) = self.picture(index, current, stage.size, cx) else {
                continue;
            };
            if current {
                self.moving.stage = Some((stage, placed));
            } else if !sliding {
                continue;
            }
            let view = match self.moving.zoom {
                Some((zoomed, zoom)) if zoomed == index => zoom.view(now, cx),
                Some(_) | None => FIT,
            };
            let places = index as f64 - self.index as f64;
            let aside = (places * pitch + travel) * toward_end();
            let room = placed_at(stage, placed.room, view, aside);
            let place = div()
                .absolute()
                .left(room.origin.x)
                .top(room.origin.y)
                .w(room.size.width)
                .h(room.size.height);
            drawn.push(if current {
                // A press on what covers a spoiler is not one on nothing.
                let covered = self
                    .pictures
                    .get(index)
                    .is_some_and(|picture| self.covered(picture));
                place
                    .when(covered, |cover| cover.occlude())
                    .child(picture)
                    .into_any_element()
            } else {
                place
                    .id(("gallery-beside", index))
                    .aria_hidden(true)
                    .child(picture)
                    .into_any_element()
            });
        }
        div().relative().size_full().children(drawn)
    }

    /// Where the current picture is drawn now.
    fn drawn_at(&self, cx: &App) -> Option<Bounds<Pixels>> {
        let (stage, placed) = self.moving.stage?;
        placed.natural?;
        let now = cx.background_executor().now();
        Some(placed_at(stage, placed.room, self.view(now, cx), 0.))
    }

    fn view(&self, now: Instant, cx: &App) -> View {
        match self.moving.zoom {
            Some((zoomed, zoom)) if zoomed == self.index => zoom.view(now, cx),
            Some(_) | None => FIT,
        }
    }

    /// Whether `press` began or ended on the current picture.
    pub(super) fn on_picture(&self, press: &ClickEvent, cx: &App) -> bool {
        let ClickEvent::Mouse(press) = press else {
            return false;
        };
        self.drawn_at(cx).is_some_and(|drawn| {
            drawn.contains(&press.down.position) || drawn.contains(&press.up.position)
        })
    }

    fn scene(&self, cx: &App) -> Option<Scene> {
        let (stage, placed) = self.moving.stage?;
        Some(Scene {
            frame: frame(stage, placed)?,
            origin: along(stage.center()),
            drawn: self.view(cx.background_executor().now(), cx),
            toward_end: toward_end(),
            carries: self.pictures.len() > 1,
            still: !Motion::of(cx).travels(),
        })
    }

    fn touched(
        &mut self,
        event: &TouchEvent,
        free: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = window.touch_time();
        let since = *self.moving.since.get_or_insert(now);
        let at_ms = now.saturating_duration_since(since).as_secs_f64() * 1000.;
        self.moving.touched = event.position;
        let (finger, place) = (event.id.0, along(event.position));
        let scene = self.scene(cx);
        let under = if !free {
            Under::Control
        } else if self
            .drawn_at(cx)
            .is_some_and(|drawn| drawn.contains(&event.position))
        {
            Under::Picture
        } else {
            Under::Nothing
        };
        let fingers = &mut self.moving.fingers;
        let heard = match event.phase {
            TouchPhase::Started => {
                // A finger anywhere stops a picture that was coasting.
                if let Some((index, Zoom::Coasting { view, .. })) = self.moving.zoom {
                    self.moving.zoom = Some((index, Zoom::Held(view)));
                }
                fingers.touched(finger, place, at_ms, under, scene)
            }
            TouchPhase::Moved => fingers.moved(finger, place, at_ms, scene),
            TouchPhase::Ended => fingers.lifted(finger, place, at_ms, false, scene),
            TouchPhase::Cancelled => fingers.lifted(finger, place, at_ms, true, scene),
        };
        if heard.taken {
            window.prevent_default();
        }
        for act in heard.acts {
            self.act(act, window, cx);
        }
    }

    /// A pan has begun over the gallery, which swipes between the pictures where it goes across
    /// and neither the thumbnails nor a zoomed picture has a use for it.
    pub(super) fn panned(&mut self, event: &ScrollEvent, window: &mut Window, cx: &App) {
        if event.source != ScrollSource::Touch
            || event.touch_phase != TouchPhase::Started
            || self.pictures.len() < 2
            || self.moving.zoomed(self.index)
        {
            return;
        }
        // A touch's pan is placed where the touch began.
        let moved = self.moving.touched - event.position;
        let thumbnails = &self.moving.thumbnails;
        let scrolls =
            thumbnails.bounds().contains(&event.position) && room_toward(thumbnails, moved.x);
        if scrolls || !touch::swipes(moved.x.into(), moved.y.into()) {
            return;
        }
        let from = self.moving.travel(cx.background_executor().now(), cx);
        if self
            .moving
            .fingers
            .swipes(event.position.x.into(), toward_end())
        {
            self.moving.slid_from = from;
            window.prevent_default();
        }
    }

    /// Where the pictures are shown for a finger that has them `travel` from their places.
    fn shown_travel(&self, travel: f64, window: &Window) -> f64 {
        let past_an_end = (travel > 0. && self.index == 0)
            || (travel < 0. && self.index + 1 == self.pictures.len());
        if past_an_end {
            rubber_band(travel, window.viewport_size().width.into())
        } else {
            travel
        }
    }

    fn act(&mut self, act: Act, window: &Window, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let at_once = !Motion::of(cx).travels();
        let zoom = |view| Some((self.index, Zoom::Held(view)));
        match act {
            Act::Hold(view) | Act::Rest(view) => self.moving.zoom = zoom(view),
            Act::Ease(view) if at_once => self.moving.zoom = zoom(view),
            Act::Ease(to) => {
                let easing = Zoom::Easing {
                    from: self.view(now, cx),
                    to,
                    since: now,
                };
                self.moving.zoom = Some((self.index, easing));
            }
            Act::Coast(view, velocity) => {
                let coasting = Zoom::Coasting {
                    view,
                    velocity,
                    at: now,
                };
                self.moving.zoom = Some((self.index, coasting));
            }
            Act::Slide(travel) => {
                let travel = self.shown_travel(self.moving.slid_from + travel, window);
                self.moving.slide = Slide::Held(travel);
            }
            Act::Land {
                travel,
                velocity,
                carried,
            } => {
                let travel = self.moving.slid_from + travel;
                let landing = swipe_lands(
                    travel,
                    velocity,
                    window.viewport_size().width.into(),
                    // A picture panned past its side goes on only to the one the pan had begun to
                    // draw in: thrown back the other way, it stays, since most of it lies that
                    // way.
                    self.index > 0 && (!carried || travel > 0.),
                    self.index + 1 < self.pictures.len() && (!carried || travel < 0.),
                );
                let shown = self.shown_travel(travel, window);
                self.settle_from(shown, landing, at_once, window, cx);
            }
            Act::SpringBack => {
                let shown = self.moving.travel(now, cx);
                self.settle_from(shown, Landing::Stays, at_once, window, cx);
            }
        }
        cx.notify();
    }

    /// Lets the pictures, `shown` from their places, go to them, the one they land on being the
    /// current.
    fn settle_from(
        &mut self,
        shown: f64,
        landing: Landing,
        at_once: bool,
        window: &Window,
        cx: &App,
    ) {
        self.moving.slid_from = 0.;
        let pitch = f64::from(window.viewport_size().width);
        // The new current picture is where the finger left it, and eases into place.
        let from = match landing {
            Landing::Stays => shown,
            Landing::Next => {
                self.index += 1;
                shown + pitch
            }
            Landing::Previous => {
                self.index -= 1;
                shown - pitch
            }
        };
        self.moving.slide = if at_once || from == 0. {
            Slide::Still
        } else {
            Slide::Easing(from, cx.background_executor().now())
        };
    }
}

/// Where a picture of `room` is drawn on `stage` as `view` has it, its place `aside` to the
/// right.
fn placed_at(stage: Bounds<Pixels>, room: Size<Pixels>, view: View, aside: f64) -> Bounds<Pixels> {
    let scale = view.scale as f32;
    let centre = stage.center() + point(px((view.x + aside) as f32), px(view.y as f32));
    let room = room.map(|side| side * scale);
    Bounds::new(centre - point(room.width / 2., room.height / 2.), room)
}
