//! What fingers on the gallery do to its current picture (the TypeScript client's
//! `useGalleryZoom.ts` and the gallery's `useSwipe`). Two fingers pinch it about their middle,
//! and pan it as they move together; on a zoomed picture one finger pans, and thrown, the
//! picture coasts; a double-tap on the picture zooms in on the point tapped, or back out. Past a
//! limit it gives a little and eases back (`gallery_zoom`). One finger on a fitted picture
//! swipes to the next or the previous, as one panning a zoomed picture past its side does.

use crate::gallery_zoom::{Frame, Grip, Point, View};
use crate::touch::{COASTING_STOPS, MAX_VELOCITY, SWIPE_SLOP, Swipe, VelocityTracker};

/// The longest a tap's finger stays down, and the longest between a double-tap's two, in
/// milliseconds.
const TAP_MS: f64 = 300.;
/// How far apart a double-tap's two taps may land.
const DOUBLE_TAP: f64 = 40.;

/// The gallery as fingers find it: its current picture, drawn at `drawn` at this moment, part-way
/// through an ease included.
#[derive(Debug, Clone, Copy)]
pub struct Scene {
    pub frame: Frame,
    /// The stage's centre, where fingers' places are.
    pub origin: Point,
    pub drawn: View,
    /// 1 where the inline end is the right, -1 where it is the left.
    pub toward_end: f64,
    /// Whether there are other pictures to carry on into.
    pub carries: bool,
    /// Whether a thrown picture stops where it was let go rather than coasting on.
    pub still: bool,
}

/// What a finger landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Under {
    Picture,
    /// A control, whose the finger is.
    Control,
    Nothing,
}

/// What the gallery is to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    /// Draws the picture so, under fingers.
    Hold(View),
    /// Eases the picture to this from where it is drawn.
    Ease(View),
    /// Draws the picture so, with nothing more to come.
    Rest(View),
    /// Lets the picture go on from here, thrown at this many pixels a millisecond.
    Coast(View, Point),
    /// Draws the pictures this far along the inline axis from their places, positive toward its
    /// end.
    Slide(f64),
    /// The finger that slid them has lifted, having gone `travel`, at `velocity`. `carried` says
    /// that it panned a zoomed picture past its side, rather than swiped.
    Land {
        travel: f64,
        velocity: f64,
        carried: bool,
    },
    /// The slide was broken off, and the pictures go back to their places.
    SpringBack,
}

/// What became of a touch.
#[derive(Debug, Default, PartialEq)]
pub struct Heard {
    /// The touch is the gallery's, and nothing else is to come of it.
    pub taken: bool,
    pub acts: Vec<Act>,
}

impl Heard {
    const NOTHING: Heard = Heard {
        taken: false,
        acts: Vec::new(),
    };

    fn taken(acts: Vec<Act>) -> Heard {
        Heard { taken: true, acts }
    }
}

/// The fingers on the gallery.
#[derive(Debug, Default)]
pub struct Fingers {
    /// Where each is, first down first, but for those on a control.
    down: Vec<(u64, Point)>,
    /// Those that landed on a control, which may swipe the pictures but not zoom them.
    on_controls: Vec<u64>,
    gesture: Option<Gesture>,
    swipe: Option<(u64, Swipe)>,
    /// One finger that has touched and not yet moved: a tap, if it lifts soon and in place.
    press: Option<Press>,
    /// Where the last tap on the picture was, and when.
    tapped: Option<(Point, f64)>,
}

#[derive(Debug, Clone, Copy)]
struct Press {
    finger: u64,
    place: Point,
    at_ms: f64,
    on_picture: bool,
}

/// Fingers holding the picture, from when they take it until the last one lifts.
#[derive(Debug)]
struct Gesture {
    scene: Scene,
    /// The view asked for when the fingers took their present grip, and that grip.
    from: View,
    grip: Grip,
    /// The view the fingers ask for now, which may lie past the picture's limits.
    asked: View,
    shown: View,
    /// The fingers' middle now.
    about: Point,
    /// The travel last handed to the gallery, if any was.
    carried: Option<f64>,
    /// One finger's recent positions, for the throw when it lifts.
    x: VelocityTracker,
    y: VelocityTracker,
}

impl Gesture {
    /// The fingers take the picture as it is drawn now.
    fn new(scene: Scene, down: &[(u64, Point)]) -> Gesture {
        let grip = grip(down, scene.origin);
        Gesture {
            scene,
            from: scene.drawn,
            grip,
            asked: scene.drawn,
            shown: scene.drawn,
            about: grip.centre,
            carried: None,
            x: VelocityTracker::default(),
            y: VelocityTracker::default(),
        }
    }

    /// The fingers holding the picture have changed: it goes on from where they left it.
    fn regrip(&mut self, down: &[(u64, Point)]) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.carried.take().is_some() {
            // What had gone past the side went to the gallery, which takes it back.
            acts.push(Act::SpringBack);
            self.asked.x = self.shown.x;
        }
        self.from = self.asked;
        self.grip = grip(down, self.scene.origin);
        self.about = self.grip.centre;
        self.x.reset();
        self.y.reset();
        acts
    }

    fn follow(&mut self, down: &[(u64, Point)], at_ms: f64) -> Vec<Act> {
        let now = grip(down, self.scene.origin);
        let alone = down.len() == 1;
        self.asked = self.from.moved(self.grip, now);
        self.about = now.centre;
        let carry = alone && self.scene.carries;
        let (shown, beyond) = self.scene.frame.held(self.asked, self.about, carry);
        self.shown = shown;
        let mut acts = vec![Act::Hold(shown)];
        if carry && (beyond != 0. || self.carried.is_some()) {
            let travel = beyond * self.scene.toward_end;
            self.carried = Some(travel);
            acts.push(Act::Slide(travel));
        }
        if alone {
            self.x.add(now.centre.x, at_ms);
            self.y.add(now.centre.y, at_ms);
        }
        acts
    }

    /// The last finger has lifted, or the system has taken the touch.
    fn finish(&self, at_ms: f64, broken: bool) -> Vec<Act> {
        let limit = |speed: f64| speed.clamp(-MAX_VELOCITY, MAX_VELOCITY);
        let thrown = if broken {
            Point::default()
        } else {
            Point {
                x: limit(self.x.velocity(at_ms)),
                y: limit(self.y.velocity(at_ms)),
            }
        };
        let rest = self.scene.frame.rested(self.asked, self.about);
        // Before a landing, which may make another picture the current one.
        let mut acts = vec![if !rest.looks_like(self.shown) {
            Act::Ease(rest)
        } else if self.carried.is_none() && !self.scene.still && thrown.length() >= COASTING_STOPS {
            Act::Coast(rest, thrown)
        } else {
            Act::Rest(rest)
        }];
        if let Some(travel) = self.carried {
            acts.push(if broken {
                Act::SpringBack
            } else {
                Act::Land {
                    travel,
                    velocity: thrown.x * self.scene.toward_end,
                    carried: true,
                }
            });
        }
        acts
    }
}

/// How the fingers hold the picture, the first two where there are more.
fn grip(down: &[(u64, Point)], origin: Point) -> Grip {
    match down {
        [] => Grip::default(),
        [(_, one)] => Grip {
            centre: one.from(origin),
            span: 0.,
        },
        [(_, one), (_, two), ..] => Grip {
            centre: Point {
                x: (one.x + two.x) / 2.,
                y: (one.y + two.y) / 2.,
            }
            .from(origin),
            span: two.from(*one).length(),
        },
    }
}

impl Fingers {
    /// Whether a finger has the pictures in its hold, swiping or zooming.
    pub fn holding(&self) -> bool {
        self.gesture.is_some() || self.swipe.is_some()
    }

    /// A finger has touched at `place`. `scene` is `None` where there is no picture to zoom, as
    /// before it is here or while it is covered.
    pub fn touched(
        &mut self,
        finger: u64,
        place: Point,
        at_ms: f64,
        under: Under,
        scene: Option<Scene>,
    ) -> Heard {
        // A second finger breaks a swipe off.
        let mut acts = match self.swipe.take() {
            Some(_) => vec![Act::SpringBack],
            None => Vec::new(),
        };
        if under == Under::Control {
            self.on_controls.push(finger);
            return Heard { taken: false, acts };
        }
        self.down.push((finger, place));
        if self.down.len() == 1 {
            self.press = Some(Press {
                finger,
                place,
                at_ms,
                on_picture: under == Under::Picture,
            });
            return Heard { taken: false, acts };
        }
        self.press = None;
        self.tapped = None;
        match (&mut self.gesture, scene) {
            (Some(gesture), _) => acts.extend(gesture.regrip(&self.down)),
            (None, Some(scene)) => self.gesture = Some(Gesture::new(scene, &self.down)),
            (None, None) => {
                return Heard { taken: false, acts };
            }
        }
        Heard::taken(acts)
    }

    /// The one finger down swipes the pictures, having touched at `from` across the screen. Only
    /// a fitted picture is swiped.
    pub fn swipes(&mut self, from: f64, toward_end: f64) -> bool {
        let finger = match (self.down.as_slice(), self.on_controls.as_slice()) {
            (&[(finger, _)], []) | ([], &[finger]) => finger,
            _ => return false,
        };
        if self.gesture.is_some() {
            return false;
        }
        self.press = None;
        self.tapped = None;
        self.swipe = Some((finger, Swipe::new(from, toward_end)));
        true
    }

    pub fn moved(&mut self, finger: u64, place: Point, at_ms: f64, scene: Option<Scene>) -> Heard {
        if let Some((swiping, swipe)) = &mut self.swipe
            && *swiping == finger
        {
            swipe.moved(place.x, at_ms);
            return Heard::taken(vec![Act::Slide(swipe.travel(place.x))]);
        }
        let Some(at) = self.down.iter_mut().find(|(each, _)| *each == finger) else {
            return Heard::NOTHING;
        };
        at.1 = place;
        if self.gesture.is_none() {
            let gone = match self.press {
                Some(press) if press.finger == finger => place.from(press.place).length(),
                Some(_) | None => return Heard::NOTHING,
            };
            if gone < SWIPE_SLOP {
                return Heard::NOTHING;
            }
            self.press = None;
            self.tapped = None;
            // On a fitted picture the finger is the gallery's, to swipe with. A zoomed one is
            // taken from where the finger is now, so it does not jump the slop's length.
            self.gesture = scene
                .filter(|scene| scene.drawn.scale > 1.)
                .map(|scene| Gesture::new(scene, &self.down));
        }
        match &mut self.gesture {
            Some(gesture) => Heard::taken(gesture.follow(&self.down, at_ms)),
            None => Heard::NOTHING,
        }
    }

    /// A finger has lifted at `place`, or with `broken` the system has taken the touch.
    pub fn lifted(
        &mut self,
        finger: u64,
        place: Point,
        at_ms: f64,
        broken: bool,
        scene: Option<Scene>,
    ) -> Heard {
        self.on_controls.retain(|each| *each != finger);
        let held = self.down.len();
        self.down.retain(|(each, _)| *each != finger);
        if let Some((swiping, swipe)) = self.swipe.take() {
            if swiping != finger {
                self.swipe = Some((swiping, swipe));
                return Heard::NOTHING;
            }
            return Heard::taken(vec![if broken {
                Act::SpringBack
            } else {
                Act::Land {
                    travel: swipe.travel(place.x),
                    velocity: swipe.velocity(at_ms),
                    carried: false,
                }
            }]);
        }
        if self.down.len() == held {
            return Heard::NOTHING;
        }
        if let Some(gesture) = &mut self.gesture {
            if !self.down.is_empty() {
                return Heard::taken(gesture.regrip(&self.down));
            }
            let acts = gesture.finish(at_ms, broken);
            self.gesture = None;
            return Heard::taken(acts);
        }
        let last = self.tapped.take();
        let tapped = self.press.take().is_some_and(|press| {
            !broken
                && press.finger == finger
                && press.on_picture
                && at_ms - press.at_ms <= TAP_MS
                && place.from(press.place).length() < SWIPE_SLOP
        });
        if !tapped {
            return Heard::NOTHING;
        }
        let second = last.is_some_and(|(there, then)| {
            at_ms - then <= TAP_MS && place.from(there).length() <= DOUBLE_TAP
        });
        match scene.filter(|_| second) {
            Some(scene) => {
                let about = place.from(scene.origin);
                Heard::taken(vec![Act::Ease(
                    scene.frame.double_tapped(scene.drawn, about),
                )])
            }
            None => {
                self.tapped = Some((place, at_ms));
                Heard::NOTHING
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gallery_zoom::{FIT, Size};

    const STAGE: Size = Size {
        width: 400.,
        height: 600.,
    };

    /// A picture that fills the stage's width, at `drawn`.
    fn scene(drawn: View) -> Option<Scene> {
        let fitted = Size {
            width: 400.,
            height: 300.,
        };
        Some(Scene {
            frame: Frame {
                stage: STAGE,
                fitted,
                natural: Size {
                    width: 1600.,
                    height: 1200.,
                },
            },
            origin: at(200., 300.),
            drawn,
            toward_end: 1.,
            carries: true,
            still: false,
        })
    }

    fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn hold(heard: &Heard) -> View {
        match heard.acts.first() {
            Some(Act::Hold(view)) if heard.taken => *view,
            _ => panic!("not held: {heard:?}"),
        }
    }

    const TWICE: View = View {
        scale: 2.,
        x: 0.,
        y: 0.,
    };

    #[test]
    fn two_fingers_pinch_about_their_middle_and_one_that_lifts_moves_nothing() {
        let mut fingers = Fingers::default();
        let first = fingers.touched(1, at(150., 300.), 0., Under::Picture, scene(FIT));
        assert_eq!(first, Heard::NOTHING);
        let second = fingers.touched(2, at(250., 300.), 10., Under::Nothing, scene(FIT));
        assert_eq!(second, Heard::taken(vec![]));
        assert!(fingers.holding());

        fingers.moved(1, at(100., 300.), 20., scene(FIT));
        let parted = hold(&fingers.moved(2, at(300., 300.), 20., scene(FIT)));
        assert!(parted.looks_like(TWICE), "{parted:?}");

        // The finger left pans from where the picture is, though it is far from their middle.
        assert_eq!(
            fingers.lifted(2, at(300., 300.), 30., false, scene(parted)),
            Heard::taken(vec![])
        );
        let panned = hold(&fingers.moved(1, at(130., 300.), 40., scene(parted)));
        assert!(panned.looks_like(View { x: 30., ..TWICE }), "{panned:?}");
        // It had come to rest, so the picture does.
        let ended = fingers.lifted(1, at(130., 300.), 400., false, scene(panned));
        assert!(
            matches!(ended.acts[..], [Act::Rest(view)] if view.looks_like(panned)),
            "{ended:?}"
        );
        assert!(!fingers.holding());
    }

    #[test]
    fn a_pinch_let_go_of_past_a_limit_eases_back() {
        let mut fingers = Fingers::default();
        fingers.touched(1, at(100., 300.), 0., Under::Picture, scene(FIT));
        fingers.touched(2, at(300., 300.), 0., Under::Picture, scene(FIT));
        fingers.moved(1, at(180., 300.), 20., scene(FIT));
        let smaller = hold(&fingers.moved(2, at(220., 300.), 20., scene(FIT)));
        assert!(smaller.scale < 1. && smaller.scale > 0.2, "{smaller:?}");
        fingers.lifted(1, at(180., 300.), 30., false, scene(smaller));
        let ended = fingers.lifted(2, at(220., 300.), 40., false, scene(smaller));
        assert_eq!(ended.acts, vec![Act::Ease(FIT)]);
    }

    #[test]
    fn one_finger_pans_a_zoomed_picture_without_a_jump_and_throws_it() {
        let mut fingers = Fingers::default();
        fingers.touched(1, at(200., 300.), 0., Under::Picture, scene(TWICE));
        assert_eq!(
            fingers.moved(1, at(205., 300.), 10., scene(TWICE)),
            Heard::NOTHING
        );
        let taken = hold(&fingers.moved(1, at(220., 300.), 20., scene(TWICE)));
        assert!(taken.looks_like(TWICE), "{taken:?}");
        let panned = hold(&fingers.moved(1, at(250., 300.), 30., scene(taken)));
        assert!(panned.looks_like(View { x: 30., ..TWICE }), "{panned:?}");
        let thrown = fingers.lifted(1, at(250., 300.), 32., false, scene(panned));
        match thrown.acts[..] {
            [Act::Coast(from, speed)] => {
                assert!(from.looks_like(panned));
                assert!((speed.x - 3.).abs() < 1e-9, "{speed:?}");
            }
            _ => panic!("{thrown:?}"),
        }
    }

    #[test]
    fn a_pan_past_the_side_carries_on_into_the_next_picture() {
        // Zoomed to twice the stage's width, the picture may go 200 either way.
        let side = View { x: -200., ..TWICE };
        let mut fingers = Fingers::default();
        fingers.touched(1, at(300., 300.), 0., Under::Picture, scene(side));
        fingers.moved(1, at(280., 300.), 10., scene(side));
        let past = fingers.moved(1, at(230., 300.), 20., scene(side));
        assert_eq!(past.acts, vec![Act::Hold(side), Act::Slide(-50.)]);

        // A second finger gives the gallery back what it took.
        let second = fingers.touched(2, at(100., 300.), 25., Under::Picture, scene(side));
        assert_eq!(second, Heard::taken(vec![Act::SpringBack]));
        fingers.lifted(2, at(100., 300.), 26., false, scene(side));

        fingers.moved(1, at(210., 300.), 30., scene(side));
        fingers.moved(1, at(190., 300.), 40., scene(side));
        let ended = fingers.lifted(1, at(190., 300.), 41., false, scene(side));
        assert_eq!(
            ended.acts,
            vec![
                Act::Rest(side),
                Act::Land {
                    travel: -40.,
                    velocity: -2.,
                    carried: true
                },
            ]
        );
    }

    #[test]
    fn a_double_tap_on_the_picture_zooms_in_and_back_out() {
        let mut fingers = Fingers::default();
        let mut tap = |x, at_ms, under, drawn| {
            fingers.touched(1, at(x, 300.), at_ms, under, scene(drawn));
            fingers.lifted(1, at(x, 300.), at_ms + 50., false, scene(drawn))
        };
        assert_eq!(tap(200., 0., Under::Picture, FIT), Heard::NOTHING);
        let zoomed = tap(210., 200., Under::Picture, FIT);
        assert!(
            matches!(zoomed.acts[..], [Act::Ease(view)] if view.scale == 2.5),
            "{zoomed:?}"
        );
        assert_eq!(tap(200., 400., Under::Picture, TWICE), Heard::NOTHING);
        assert_eq!(
            tap(200., 500., Under::Picture, TWICE).acts,
            vec![Act::Ease(FIT)]
        );
        // Too long apart, too far apart, and beside the picture.
        assert_eq!(tap(200., 1000., Under::Picture, FIT), Heard::NOTHING);
        assert_eq!(tap(200., 1400., Under::Picture, FIT), Heard::NOTHING);
        assert_eq!(tap(250., 1500., Under::Picture, FIT), Heard::NOTHING);
        assert_eq!(tap(250., 1600., Under::Nothing, FIT), Heard::NOTHING);
        assert_eq!(tap(250., 1700., Under::Picture, FIT), Heard::NOTHING);
    }

    #[test]
    fn one_finger_swipes_a_fitted_picture_and_a_second_breaks_it_off() {
        let mut fingers = Fingers::default();
        fingers.touched(1, at(300., 300.), 0., Under::Picture, scene(FIT));
        assert_eq!(
            fingers.moved(1, at(280., 300.), 10., scene(FIT)),
            Heard::NOTHING
        );
        assert!(fingers.swipes(300., -1.));
        assert_eq!(
            fingers.moved(1, at(200., 300.), 20., scene(FIT)),
            Heard::taken(vec![Act::Slide(100.)])
        );
        fingers.moved(1, at(180., 300.), 30., scene(FIT));
        assert_eq!(
            fingers.lifted(1, at(180., 300.), 31., false, scene(FIT)),
            Heard::taken(vec![Act::Land {
                travel: 120.,
                velocity: 2.,
                carried: false
            }])
        );

        fingers.touched(1, at(300., 300.), 100., Under::Nothing, scene(FIT));
        assert!(fingers.swipes(300., 1.));
        assert_eq!(
            fingers
                .touched(2, at(100., 300.), 110., Under::Picture, scene(FIT))
                .acts,
            vec![Act::SpringBack]
        );
        assert!(!fingers.swipes(300., 1.), "two fingers do not swipe");
    }

    #[test]
    fn a_finger_on_a_control_is_the_controls() {
        let mut fingers = Fingers::default();
        fingers.touched(1, at(20., 20.), 0., Under::Control, scene(TWICE));
        assert_eq!(
            fingers.moved(1, at(60., 20.), 10., scene(TWICE)),
            Heard::NOTHING
        );
        assert_eq!(
            fingers.lifted(1, at(60., 20.), 20., false, scene(TWICE)),
            Heard::NOTHING
        );
        // But it may swipe from one, as from what covers a spoiler.
        fingers.touched(1, at(200., 300.), 30., Under::Control, None);
        assert!(fingers.swipes(200., 1.));
        assert_eq!(
            fingers.moved(1, at(260., 300.), 40., None),
            Heard::taken(vec![Act::Slide(60.)])
        );
    }
}
