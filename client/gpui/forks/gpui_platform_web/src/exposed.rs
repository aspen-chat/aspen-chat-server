//! Aspen fork: where a native view shows through the canvas with nothing of the application's over
//! it, which is where the page under the canvas hears the pointer, and what is left of the window
//! around that, where the application does.

/// A rectangle in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rect {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

impl Rect {
    pub(crate) fn is_empty(&self) -> bool {
        self.width <= 0. || self.height <= 0.
    }

    pub(crate) fn intersect(&self, other: &Rect) -> Rect {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Rect {
            x,
            y,
            width: (self.x + self.width).min(other.x + other.width) - x,
            height: (self.y + self.height).min(other.y + other.height) - y,
        }
    }

    /// What is left of this rectangle without `cover`, as rectangles that do not overlap.
    fn without(&self, cover: &Rect) -> Vec<Rect> {
        let cut = self.intersect(cover);
        if cut.is_empty() {
            return vec![*self];
        }
        let (right, bottom) = (cut.x + cut.width, cut.y + cut.height);
        [
            Rect {
                height: cut.y - self.y,
                ..*self
            },
            Rect {
                y: bottom,
                height: self.y + self.height - bottom,
                ..*self
            },
            Rect {
                x: self.x,
                width: cut.x - self.x,
                ..cut
            },
            Rect {
                x: right,
                width: self.x + self.width - right,
                ..cut
            },
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect()
    }
}

/// The parts of `view` that none of `covers` covers, none overlapping another.
pub(crate) fn exposed(view: Rect, covers: &[Rect]) -> Vec<Rect> {
    let mut left = vec![view];
    left.retain(|part| !part.is_empty());
    for cover in covers {
        left = left.iter().flat_map(|part| part.without(cover)).collect();
    }
    left
}

#[cfg(test)]
mod tests {
    use super::{Rect, exposed};

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_view_with_nothing_over_it_is_exposed_whole() {
        let view = rect(10., 10., 100., 50.);
        assert_eq!(exposed(view, &[]), [view]);
        assert_eq!(exposed(view, &[rect(200., 0., 10., 10.)]), [view]);
        assert_eq!(exposed(rect(10., 10., 0., 50.), &[]), []);
    }

    #[test]
    fn a_view_wholly_covered_is_exposed_nowhere() {
        let view = rect(10., 10., 100., 50.);
        assert_eq!(exposed(view, &[rect(0., 0., 500., 500.)]), []);
        let halves = [rect(0., 0., 60., 500.), rect(60., 0., 500., 500.)];
        assert_eq!(exposed(view, &halves), []);
    }

    /// Every point is exposed by one part exactly, or covered.
    #[test]
    fn what_is_left_around_covers_that_overlap_is_the_rest_once() {
        let view = rect(0., 0., 20., 20.);
        let covers = [
            rect(5., 5., 8., 8.),
            rect(10., 2., 4., 6.),
            rect(18., 0., 9., 3.),
        ];
        let parts = exposed(view, &covers);
        let holds = |part: &Rect, x: f64, y: f64| {
            x >= part.x && x < part.x + part.width && y >= part.y && y < part.y + part.height
        };
        for (x, y) in (0..20).flat_map(|x| (0..20).map(move |y| (x as f64 + 0.5, y as f64 + 0.5))) {
            let covered = covers.iter().any(|cover| holds(cover, x, y));
            let shown = parts.iter().filter(|part| holds(part, x, y)).count();
            assert_eq!(shown, usize::from(!covered), "({x}, {y})");
        }
    }
}
