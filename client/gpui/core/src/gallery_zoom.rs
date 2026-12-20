//! The arithmetic of zooming a picture in the gallery: how fingers' travel becomes a view of it,
//! how far it may be zoomed and panned, and where it comes to rest (the TypeScript client's
//! `galleryZoom.ts`, held to it by `spec/touch_vectors.json`). Points are in logical pixels from
//! the stage's centre, where a fitted picture's centre is, `x` growing to the right and `y`
//! downwards.

use crate::touch::{Range, coast, rubber_band};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn from(self, other: Point) -> Point {
        Point {
            x: self.x - other.x,
            y: self.y - other.y,
        }
    }

    /// How far it is from where points are measured from.
    pub fn length(self) -> f64 {
        self.x.hypot(self.y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

/// How a picture is drawn over its fitted place: `scale` times its fitted size, its centre `x`
/// and `y` from the stage's.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct View {
    pub scale: f64,
    pub x: f64,
    pub y: f64,
}

/// A picture fitted to the stage, as the gallery shows one nobody has zoomed.
pub const FIT: View = View {
    scale: 1.,
    x: 0.,
    y: 0.,
};

/// What a picture is zoomed within: the stage, the picture as fitted to it, and its original.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Frame {
    pub stage: Size,
    pub fitted: Size,
    pub natural: Size,
}

/// Where fingers hold a picture: their middle, and how far apart they are (0 for one finger).
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
pub struct Grip {
    pub centre: Point,
    pub span: f64,
}

/// How many times its fitted size any picture may be zoomed to.
const ZOOM_OVER_FIT: f64 = 4.;
/// How many times its fitted size a double-tap zooms a picture to, where it may go that far.
const DOUBLE_TAP_ZOOM: f64 = 2.5;
/// The least scale fingers can pinch a view to. Two fingers on one point span nothing, and from a
/// scale of zero no later span could scale the view back.
const LEAST_SCALE: f64 = 0.05;

impl Frame {
    /// The furthest a picture zooms: [`ZOOM_OVER_FIT`] times its fitted size, or further where
    /// its original has more to show, to one of its pixels per logical pixel.
    fn max_scale(&self) -> f64 {
        let original = if self.fitted.width > 0. {
            self.natural.width / self.fitted.width
        } else {
            0.
        };
        original.max(ZOOM_OVER_FIT)
    }

    /// Where a picture's centre may rest at `scale`, along each axis: anywhere that keeps the
    /// stage covered where the picture is larger than it, and at its centre where it is not.
    fn pan_range(&self, scale: f64) -> (Range, Range) {
        let reach = |fitted: f64, stage: f64| {
            let most = ((fitted * scale - stage) / 2.).max(0.);
            Range {
                min: -most,
                max: most,
            }
        };
        (
            reach(self.fitted.width, self.stage.width),
            reach(self.fitted.height, self.stage.height),
        )
    }

    /// A scale past either limit gives ever less, as a list pulled past its end does.
    fn resisted_scale(&self, scale: f64) -> f64 {
        let max = self.max_scale();
        if scale > max {
            max * (1. + rubber_band(scale / max - 1., 1.))
        } else if scale < 1. {
            1. / (1. + rubber_band(1. / scale - 1., 1.))
        } else {
            scale
        }
    }

    /// What is shown while fingers whose middle is at `about` ask for `asked`: zoomed or panned
    /// past a limit, the picture gives a little. With `carry`, a picture panned past the stage's
    /// side stops at it instead, and the second value is how far past it was asked to go, for the
    /// gallery to draw the next picture in by.
    pub fn held(&self, asked: View, about: Point, carry: bool) -> (View, f64) {
        let at = asked.zoomed_about(about, self.resisted_scale(asked.scale));
        let (across, down) = self.pan_range(at.scale);
        let x = if carry {
            across.clamp(at.x)
        } else {
            across.shown(at.x, self.stage.width)
        };
        let view = View {
            scale: at.scale,
            x,
            y: down.shown(at.y, self.stage.height),
        };
        (view, if carry { at.x - x } else { 0. })
    }

    /// Where the picture rests once fingers whose middle was at `about` let go of `asked`: within
    /// the limits of its scale, about that point, and of its panning.
    pub fn rested(&self, asked: View, about: Point) -> View {
        let at = asked.zoomed_about(about, asked.scale.max(1.).min(self.max_scale()));
        let (across, down) = self.pan_range(at.scale);
        View {
            scale: at.scale,
            x: across.clamp(at.x),
            y: down.clamp(at.y),
        }
    }

    /// Where a double-tap at `about` takes `view`: a fitted picture zooms in on the point tapped,
    /// and a zoomed one goes back to fitted.
    pub fn double_tapped(&self, view: View, about: Point) -> View {
        if view.scale > 1. {
            return FIT;
        }
        let scale = DOUBLE_TAP_ZOOM.min(self.max_scale());
        self.rested(FIT.zoomed_about(about, scale), about)
    }

    /// A picture thrown at `velocity` (pixels a millisecond along each axis), `elapsed_ms` later,
    /// and its speed then: it slows as a thrown list does and stops dead at the edge of where it
    /// may rest.
    pub fn coasted(&self, view: View, velocity: Point, elapsed_ms: f64) -> (View, Point) {
        let (across, down) = self.pan_range(view.scale);
        let along = |position: f64, speed: f64, limits: Range| {
            let (slowed, travelled) = coast(speed, elapsed_ms);
            let reached = position + travelled;
            let kept = limits.clamp(reached);
            (kept, if kept == reached { slowed } else { 0. })
        };
        let (x, speed_x) = along(view.x, velocity.x, across);
        let (y, speed_y) = along(view.y, velocity.y, down);
        (
            View {
                scale: view.scale,
                x,
                y,
            },
            Point {
                x: speed_x,
                y: speed_y,
            },
        )
    }
}

impl View {
    /// The view at `scale`, with whatever of the picture is at `about` still there.
    fn zoomed_about(self, about: Point, scale: f64) -> View {
        let ratio = scale / self.scale;
        View {
            scale,
            x: about.x - (about.x - self.x) * ratio,
            y: about.y - (about.y - self.y) * ratio,
        }
    }

    /// The view fingers ask for when they held this one at `was` and are now at `now`: what was
    /// under their middle stays under it, and the picture grows as they part. It may be zoomed or
    /// panned further than a picture goes; [`Frame::held`] and [`Frame::rested`] say what is
    /// shown of it.
    pub fn moved(self, was: Grip, now: Grip) -> View {
        let parted = if was.span > 0. {
            now.span / was.span
        } else {
            1.
        };
        let at = self.zoomed_about(was.centre, (self.scale * parted).max(LEAST_SCALE));
        View {
            scale: at.scale,
            x: at.x + now.centre.x - was.centre.x,
            y: at.y + now.centre.y - was.centre.y,
        }
    }

    /// Whether the two are drawn alike, nearer than the eye can tell.
    pub fn looks_like(self, other: View) -> bool {
        (self.scale - other.scale).abs() < 0.001
            && (self.x - other.x).abs() < 0.5
            && (self.y - other.y).abs() < 0.5
    }

    /// The view `eased` of the way (0 to 1) from this one to `to`.
    pub fn toward(self, to: View, eased: f64) -> View {
        let between = |from: f64, to: f64| from + (to - from) * eased;
        View {
            scale: between(self.scale, to.scale),
            x: between(self.x, to.x),
            y: between(self.y, to.y),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::touch::tests::{VECTORS, close};

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        zoom: Vec<Zoom>,
    }

    /// Fingers that take `from` at `was`, move to `now`, and let go, or tap there twice.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Zoom {
        frame: Frame,
        from: View,
        was: Grip,
        now: Grip,
        carry: bool,
        asked: View,
        held: View,
        beyond: f64,
        rested: View,
        double_tapped: View,
        thrown: Point,
        elapsed_ms: f64,
        coasted: View,
        speed: Point,
    }

    fn assert_view(is: View, should_be: View, what: &str) {
        assert!(
            close(is.scale, should_be.scale)
                && close(is.x, should_be.x)
                && close(is.y, should_be.y),
            "{what}: {is:?}, not {should_be:?}"
        );
    }

    #[test]
    fn fingers_zoom_a_picture_as_the_vectors_say() {
        let vectors: Vectors = serde_json::from_str(VECTORS).unwrap();
        assert!(!vectors.zoom.is_empty());
        for case in vectors.zoom {
            let asked = case.from.moved(case.was, case.now);
            assert_view(asked, case.asked, "asked");
            let about = case.now.centre;
            let (held, beyond) = case.frame.held(asked, about, case.carry);
            assert_view(held, case.held, "held");
            assert!(close(beyond, case.beyond), "{beyond}, not {}", case.beyond);
            let rested = case.frame.rested(asked, about);
            assert_view(rested, case.rested, "rested");
            assert_view(
                case.frame.double_tapped(case.from, about),
                case.double_tapped,
                "double-tapped",
            );
            let (coasted, speed) = case.frame.coasted(rested, case.thrown, case.elapsed_ms);
            assert_view(coasted, case.coasted, "coasted");
            assert!(close(speed.x, case.speed.x) && close(speed.y, case.speed.y));
        }
    }

    #[test]
    fn what_was_under_a_point_stays_there_as_a_picture_zooms() {
        let from = View {
            scale: 1.5,
            x: 30.,
            y: 10.,
        };
        let about = Point { x: 120., y: -40. };
        let to = from.zoomed_about(about, 3.);
        assert!(close((about.x - from.x) / 1.5, (about.x - to.x) / 3.));
        assert!(close((about.y - from.y) / 1.5, (about.y - to.y) / 3.));
    }
}
