//! Aspen fork: which of a Mac's `wheel` events are a mouse wheel's notches. Safari and Chrome give
//! both a wheel's notches and a trackpad's travel in pixels there, and only a trackpad's stretches
//! what it scrolls past its end.

/// How long after a wheel's last event the next is the same turn of it, in milliseconds. A trackpad
/// is not taken up within it.
const TURN_MS: f64 = 300.;

/// How far macOS counts a wheel to have moved for each whole line AppKit gives, in both engines
/// (`kScrollbarPixelsPerCocoaTick`, `Scrollbar::pixelsPerLineStep`).
const PIXELS_PER_LINE: f64 = 40.;

/// How `wheelDelta` counts each pixel of `delta` where an engine works one out from the other.
const WHEEL_DELTA_PER_PIXEL: f64 = 3.;

/// One axis of a `wheel` event in pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Axis {
    pub delta: f64,
    /// `wheelDeltaX` or `wheelDeltaY`, which is not standard: `None` where a browser has none.
    pub wheel_delta: Option<f64>,
}

/// The wheel as it was last turned.
#[derive(Debug, Default)]
pub(crate) struct Wheel {
    /// When its last event came, while what came last was a wheel's.
    turned: Option<f64>,
}

impl Wheel {
    /// Whether the event of `axes` at `now`, in milliseconds, is a mouse wheel's. One that could be
    /// either is the wheel's while it is turning: accelerated, a turn passes through distances a
    /// trackpad gives too, and its first notch is none of them.
    pub fn turns(&mut self, axes: [Axis; 2], now: f64) -> bool {
        let turning = self.turned.is_some_and(|at| now - at < TURN_MS);
        let wheel = turning || axes.into_iter().any(is_notch);
        self.turned = wheel.then_some(now);
        wheel
    }
}

/// Whether only a wheel's notch moves as `axis` did.
fn is_notch(axis: Axis) -> bool {
    let Some(wheel_delta) = axis.wheel_delta else {
        return false;
    };
    if axis.delta == 0. {
        return false;
    }
    // Chrome counts a wheel's notches in `wheelDelta`, 120 each, and their accelerated travel in
    // `delta`, and works out a trackpad's `wheelDelta` from its `delta`, cut to a whole number.
    if (wheel_delta + axis.delta * WHEEL_DELTA_PER_PIXEL).abs() > 1. {
        return true;
    }
    // Safari works both out from the travel, which for a wheel is in lines of 16.16 fixed point: a
    // tenth of a line, its slowest notch, is 4.000244140625 pixels. A trackpad's is in whole
    // pixels, or the simple fractions of one that zooming the page makes of them.
    let steps = axis.delta * 65536. / PIXELS_PER_LINE;
    let is_whole = |value: f64| (value - value.round()).abs() < 0.02;
    is_whole(steps) && (axis.delta * 4.).fract() != 0.
}

#[cfg(test)]
mod tests {
    use super::{Axis, TURN_MS, Wheel};

    const STILL: Axis = Axis {
        delta: 0.,
        wheel_delta: Some(0.),
    };

    fn down(delta: f64, wheel_delta: f64) -> [Axis; 2] {
        [
            STILL,
            Axis {
                delta,
                wheel_delta: Some(wheel_delta),
            },
        ]
    }

    /// A wheel's travel over `tenths` of a line, as AppKit counts it.
    fn notches(tenths: f64) -> f64 {
        (tenths * 6553.6).round() / 65536. * 40.
    }

    #[test]
    fn a_wheel_turned_is_told_from_a_trackpad_in_chrome() {
        for (ticks, tenths) in [(1., 1.), (1., 3.), (2., 14.), (9., 171.), (-1., -1.)] {
            let delta = notches(tenths);
            assert!(
                Wheel::default().turns(down(delta, -120. * ticks), 0.),
                "{ticks} notches moving {delta}"
            );
        }
        // Zoomed, both are divided alike, and `wheelDelta` is cut to a whole number.
        assert!(Wheel::default().turns(down(notches(1.) / 1.1, (-120_f64 / 1.1).trunc()), 0.));
    }

    #[test]
    fn a_wheel_turned_is_told_from_a_trackpad_in_safari() {
        for tenths in [1., 2., 3., 7., 12., 33., -1., -4.] {
            let delta = notches(tenths);
            assert!(
                Wheel::default().turns(down(delta, (-3. * delta).trunc()), 0.),
                "{delta}"
            );
        }
    }

    #[test]
    fn no_trackpad_turns_a_wheel_at_any_zoom() {
        // The zooms Chrome offers, over which it divides what it tells the page.
        for zoom in [
            0.25,
            1. / 3.,
            0.5,
            2. / 3.,
            0.75,
            0.8,
            0.9,
            1.,
            1.1,
            1.25,
            1.5,
            1.75,
            2.,
            2.5,
            3.,
            4.,
            5.,
        ] {
            let mut wheel = Wheel::default();
            for pixels in (-400..=400).map(f64::from) {
                let delta = f64::from((pixels / zoom) as f32);
                assert!(
                    !wheel.turns(down(delta, (-3. * pixels / zoom).trunc()), 0.),
                    "{pixels} pixels at a zoom of {zoom}"
                );
            }
        }
    }

    #[test]
    fn a_turn_goes_on_through_what_either_could_have_sent() {
        let mut wheel = Wheel::default();
        // Ten tenths of a line at once are forty whole pixels.
        let either = down(40., -120.);
        assert!(!wheel.turns(either, 0.));
        assert!(wheel.turns(down(notches(1.), -120.), 10.));
        assert!(wheel.turns(either, 100.));
        assert!(wheel.turns(either, 90. + TURN_MS));
        assert!(!wheel.turns(either, 90. + 2. * TURN_MS + 1.));
    }

    #[test]
    fn a_browser_without_wheel_delta_tells_of_no_wheel() {
        let axis = Axis {
            delta: notches(1.),
            wheel_delta: None,
        };
        assert!(!Wheel::default().turns([STILL, axis], 0.));
    }
}
