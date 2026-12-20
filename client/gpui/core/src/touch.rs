//! The arithmetic of a finger that moves something: how fast it was going as it lifted, which way
//! that throws what it holds, how far past an end it may pull, and how a thrown thing coasts
//! (the TypeScript client's `scrollPhysics.ts`, `gallerySwipe.ts`, and `Drawer.tsx`, held to
//! them by `spec/touch_vectors.json`). Distances are logical pixels and times milliseconds.

use serde::Deserialize;

/// How far a finger moves before a swipe is told from a scroll or a tap.
pub const SWIPE_SLOP: f64 = 10.;
/// How much further along a swipe's axis than across it a finger must have moved.
pub const ALONG_RATIO: f64 = 1.2;
/// How fast a finger must be moving as it lifts to throw what it holds, in pixels a millisecond.
pub const FLICK: f64 = 0.3;
/// What fraction of its speed a coasting thing keeps each millisecond.
const DECELERATION: f64 = 0.998;
/// Below this speed, in pixels a millisecond, a coasting thing has stopped.
pub const COASTING_STOPS: f64 = 0.03;
/// The fastest a finger throws a thing, in pixels a millisecond.
pub const MAX_VELOCITY: f64 = 8.;
/// How far back a release looks for the finger's speed, in milliseconds.
const VELOCITY_WINDOW_MS: f64 = 100.;
/// How much of a pull past an end shows, as a fraction of the room it is pulled across, at the
/// most.
const PULL_LIMIT: f64 = 0.55;

/// The least and the most of where something may rest.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Range {
    pub min: f64,
    pub max: f64,
}

impl Range {
    /// `at`, kept within the range.
    pub fn clamp(self, at: f64) -> f64 {
        at.max(self.min).min(self.max)
    }

    /// Where a thing dragged to `at`, which may lie past the range, is shown in `room`.
    pub fn shown(self, at: f64, room: f64) -> f64 {
        if at < self.min {
            self.min + rubber_band(at - self.min, room)
        } else if at > self.max {
            self.max + rubber_band(at - self.max, room)
        } else {
            at
        }
    }
}

/// Where a thing pulled `beyond` past an end is shown: the pull shows less and less as it grows,
/// and never more than [`PULL_LIMIT`] of `room`.
pub fn rubber_band(beyond: f64, room: f64) -> f64 {
    let limit = room * PULL_LIMIT;
    if beyond == 0. || limit == 0. {
        return 0.;
    }
    beyond.signum() * (1. - 1. / (beyond.abs() * PULL_LIMIT / limit + 1.)) * limit
}

/// A coasting thing's speed after `elapsed_ms`, and how far it went meanwhile.
pub fn coast(velocity: f64, elapsed_ms: f64) -> (f64, f64) {
    let kept = DECELERATION.powf(elapsed_ms);
    (
        velocity * kept,
        // The integral of v·k^t from 0 to the elapsed time.
        velocity * (kept - 1.) / DECELERATION.ln(),
    )
}

/// A finger's recent positions along one axis, for its speed as it lifts.
#[derive(Debug, Clone, Default)]
pub struct VelocityTracker {
    /// Each a position and when it was there.
    samples: Vec<(f64, f64)>,
}

impl VelocityTracker {
    pub fn reset(&mut self) {
        self.samples.clear();
    }

    pub fn add(&mut self, position: f64, at_ms: f64) {
        self.samples.push((position, at_ms));
        self.samples
            .retain(|(_, sampled)| at_ms - sampled <= VELOCITY_WINDOW_MS);
    }

    /// Pixels a millisecond, positive where the position grew; zero for a finger that rested
    /// before it lifted.
    pub fn velocity(&self, at_ms: f64) -> f64 {
        let (Some(&(from, first)), Some(&(to, last))) = (self.samples.first(), self.samples.last())
        else {
            return 0.;
        };
        if at_ms - last > VELOCITY_WINDOW_MS / 2. || last <= first {
            return 0.;
        }
        (to - from) / (last - first)
    }
}

/// A finger that swipes along the inline axis, followed from where it touched.
#[derive(Debug)]
pub struct Swipe {
    from: f64,
    /// 1 where the inline end is the right, -1 where it is the left.
    toward_end: f64,
    tracker: VelocityTracker,
}

impl Swipe {
    pub fn new(from: f64, toward_end: f64) -> Swipe {
        Swipe {
            from,
            toward_end,
            tracker: VelocityTracker::default(),
        }
    }

    /// How far a finger at `x` has gone, positive toward the inline end, as every travel is.
    pub fn travel(&self, x: f64) -> f64 {
        (x - self.from) * self.toward_end
    }

    /// The finger is now at `x`.
    pub fn moved(&mut self, x: f64, at_ms: f64) {
        self.tracker.add(self.travel(x), at_ms);
    }

    /// How fast it is going as it lifts, the same way as its travel.
    pub fn velocity(&self, at_ms: f64) -> f64 {
        self.tracker.velocity(at_ms)
    }
}

/// Whether a finger that has moved `along` a swipe's axis and `across` it, past the slop, swipes
/// rather than scrolls.
pub fn swipes(along: f64, across: f64) -> bool {
    along.abs() > across.abs() * ALONG_RATIO
}

/// Whether a drawer `shown` of the way out (0 to 1), let go of by a finger moving at `velocity`
/// the way that draws it out, settles open: as it was thrown, else whichever way it is more than
/// half.
pub fn drawer_opens(shown: f64, velocity: f64) -> bool {
    velocity > FLICK || (velocity >= -FLICK && shown > 0.5)
}

/// Which picture a swipe lands on when the finger lifts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landing {
    Previous,
    Stays,
    Next,
}

/// Where a swipe lands: `travel` is how far the finger moved along the inline axis since it
/// touched, positive toward the inline end, `velocity` how fast it was moving as it lifted, the
/// same way, and `width` how far apart the pictures stand. A finger moving toward the end drags
/// the previous picture in from the start, so a throw or a drag past halfway that way lands on
/// it, and the other way on the next; one that came to rest short of halfway, or was thrown
/// toward a picture that is not there, lands where it was.
pub fn swipe_lands(
    travel: f64,
    velocity: f64,
    width: f64,
    has_previous: bool,
    has_next: bool,
) -> Landing {
    let toward = if velocity.abs() > FLICK {
        velocity
    } else if travel.abs() > width / 2. {
        travel
    } else {
        return Landing::Stays;
    };
    if toward < 0. && has_next {
        Landing::Next
    } else if toward > 0. && has_previous {
        Landing::Previous
    } else {
        Landing::Stays
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const VECTORS: &str = include_str!("../../../../spec/touch_vectors.json");

    /// Whether `a` is `b`, but for the last digits two languages' powers and logarithms may
    /// round apart.
    pub(crate) fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9 * a.abs().max(b.abs()).max(1.)
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        rubber_band: Vec<RubberBand>,
        shown: Vec<Shown>,
        coast: Vec<Coast>,
        velocity: Vec<Velocity>,
        swipe: Vec<Swipe>,
    }

    #[derive(Deserialize)]
    struct RubberBand {
        beyond: f64,
        room: f64,
        shown: f64,
    }

    #[derive(Deserialize)]
    struct Shown {
        at: f64,
        range: Range,
        room: f64,
        shown: f64,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Coast {
        velocity: f64,
        elapsed_ms: f64,
        kept: f64,
        travelled: f64,
    }

    #[derive(Deserialize)]
    struct Velocity {
        /// Positions, each with when it was there.
        samples: Vec<(f64, f64)>,
        at: f64,
        velocity: f64,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Swipe {
        travel: f64,
        velocity: f64,
        width: f64,
        has_previous: bool,
        has_next: bool,
        outcome: i32,
    }

    #[test]
    fn touches_move_things_as_the_vectors_say() {
        let vectors: Vectors = serde_json::from_str(VECTORS).unwrap();
        for case in vectors.rubber_band {
            let shown = rubber_band(case.beyond, case.room);
            assert!(close(shown, case.shown), "{shown} for {}", case.beyond);
        }
        for case in vectors.shown {
            let shown = case.range.shown(case.at, case.room);
            assert!(close(shown, case.shown), "{shown} for {}", case.at);
        }
        for case in vectors.coast {
            let (kept, travelled) = coast(case.velocity, case.elapsed_ms);
            assert!(close(kept, case.kept) && close(travelled, case.travelled));
        }
        for case in vectors.velocity {
            let mut tracker = VelocityTracker::default();
            for (position, at) in &case.samples {
                tracker.add(*position, *at);
            }
            let velocity = tracker.velocity(case.at);
            assert!(
                close(velocity, case.velocity),
                "{velocity} {:?}",
                case.samples
            );
        }
        for case in vectors.swipe {
            let landing = swipe_lands(
                case.travel,
                case.velocity,
                case.width,
                case.has_previous,
                case.has_next,
            );
            let outcome = match landing {
                Landing::Previous => -1,
                Landing::Stays => 0,
                Landing::Next => 1,
            };
            assert_eq!(
                outcome, case.outcome,
                "{} at {}",
                case.travel, case.velocity
            );
        }
    }

    #[test]
    fn a_drawer_goes_as_it_is_thrown_or_past_half() {
        assert!(drawer_opens(0.1, 0.5));
        assert!(!drawer_opens(0.9, -0.5));
        assert!(drawer_opens(0.51, 0.));
        assert!(drawer_opens(0.51, -0.3));
        assert!(!drawer_opens(0.5, 0.));
        assert!(!drawer_opens(0.4, 0.3));
    }

    #[test]
    fn a_swipe_goes_mostly_along_its_axis() {
        assert!(swipes(-12.1, 10.));
        assert!(!swipes(12., 10.));
    }
}
