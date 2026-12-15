//! Where a picture is cut to make an icon (`crop.ts`): a circle the reader places, which never
//! leaves the picture, and the square it inscribes, scaled to at most [`ICON_MAX_SIZE`].

/// A circle inside a picture, in the picture's own pixels, its centre from the top left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Circle {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
}

/// A square of the picture, its corner from the top left corner, in the picture's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Square {
    pub x: f64,
    pub y: f64,
    pub size: f64,
}

/// The smallest circle worth cutting, in the picture's pixels.
pub const MIN_RADIUS: f64 = 16.;
/// The longest side of an icon made; a larger cut is scaled down to it.
pub const ICON_MAX_SIZE: u32 = 512;

/// The largest radius a circle inside a `width` by `height` picture can have.
pub fn max_radius(width: f64, height: f64) -> f64 {
    MIN_RADIUS.max(width.min(height) / 2.)
}

impl Circle {
    /// Where the reader starts: the largest circle, in the middle.
    pub fn initial(width: f64, height: f64) -> Circle {
        Circle {
            x: width / 2.,
            y: height / 2.,
            radius: max_radius(width, height),
        }
    }

    /// The nearest circle to this one that lies wholly inside the picture: the radius held to
    /// what fits first, then the centre kept a radius from every edge, so the circle may sit
    /// against an edge or in a corner but never cross one.
    pub fn clamped(self, width: f64, height: f64) -> Circle {
        let radius = self.radius.max(MIN_RADIUS).min(max_radius(width, height));
        Circle {
            x: self.x.max(radius).min(width - radius),
            y: self.y.max(radius).min(height - radius),
            radius,
        }
    }

    /// The square the circle inscribes, which is what is cut.
    pub fn bounding_square(self) -> Square {
        Square {
            x: self.x - self.radius,
            y: self.y - self.radius,
            size: self.radius * 2.,
        }
    }

    /// The side of the icon made from it: its diameter, at most [`ICON_MAX_SIZE`].
    pub fn icon_size(self) -> u32 {
        let diameter = (self.radius * 2.).round().max(1.);
        // Within `u32` for any picture a device can decode.
        (diameter as u32).min(ICON_MAX_SIZE)
    }
}

/// How large the picture is shown, so it fits in `max_width` by `max_height` without growing.
pub fn fit_scale(width: f64, height: f64, max_width: f64, max_height: f64) -> f64 {
    1f64.min(max_width / width).min(max_height / height)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `crop.test.ts`'s cases.
    #[test]
    fn it_starts_with_the_largest_centred_circle() {
        assert_eq!(
            Circle::initial(400., 300.),
            Circle {
                x: 200.,
                y: 150.,
                radius: 150.
            }
        );
        assert_eq!(max_radius(20., 20.), MIN_RADIUS);
    }

    #[test]
    fn the_circle_stays_inside_the_picture_radius_first() {
        let circle = |x, y, radius| Circle { x, y, radius };
        assert_eq!(
            circle(0., 0., 50.).clamped(400., 300.),
            circle(50., 50., 50.)
        );
        assert_eq!(
            circle(1000., 1000., 50.).clamped(400., 300.),
            circle(350., 250., 50.)
        );
        assert_eq!(
            circle(200., 150., 999.).clamped(400., 300.),
            circle(200., 150., 150.)
        );
        assert_eq!(circle(10., 10., 1.).clamped(400., 300.).radius, MIN_RADIUS);
    }

    #[test]
    fn it_cuts_the_circles_square_and_caps_the_icons_size() {
        let circle = |x, y, radius| Circle { x, y, radius };
        assert_eq!(
            circle(100., 80., 50.).bounding_square(),
            Square {
                x: 50.,
                y: 30.,
                size: 100.
            }
        );
        assert_eq!(circle(0., 0., 50.).icon_size(), 100);
        assert_eq!(circle(0., 0., 1000.).icon_size(), ICON_MAX_SIZE);
    }

    #[test]
    fn the_preview_is_scaled_down_to_fit_but_never_up() {
        assert_eq!(fit_scale(800., 600., 400., 400.), 0.5);
        assert_eq!(fit_scale(100., 100., 400., 400.), 1.);
    }
}
