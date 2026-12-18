//! The size a picture is decoded at: as large as it is drawn, in the device's pixels, and never
//! larger than the picture itself. A picture fetched as a 1707×960 preview and drawn in a 569×320
//! box takes a ninth of the memory decoded to fit, and draws the same.
//!
//! Everything a picture is asked to be drawn as since it was last decoded is merged into one
//! [`Want`], so one decoding serves every place that draws it: the largest of each. A decoding
//! that no longer covers what is asked ([`Want::covered_by`]) is made again, larger.

use serde::{Deserialize, Serialize};

/// Each side of a box is rounded up to a multiple of this many device pixels before a picture
/// is fitted to it, so a pane dragged wider decodes a picture again once per step, not once per
/// pixel. A picture decoded for a rounded box is at most this much wider than it is drawn.
pub const BOX_STEP: u32 = 32;

/// A box in device pixels, each side rounded up to [`BOX_STEP`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct DrawnBox {
    width: u32,
    height: u32,
}

impl DrawnBox {
    /// `width` × `height` device pixels, rounded up. A side that is not a finite number past
    /// `u32`'s range (a column not measured yet, which is drawn as wide as it is) is as wide as
    /// any picture; one of zero or less is a step.
    fn new(width: f32, height: f32) -> DrawnBox {
        fn side(length: f32) -> u32 {
            if length.is_nan() || length <= 0. {
                return BOX_STEP;
            }
            if !length.is_finite() || length >= (u32::MAX - BOX_STEP) as f32 {
                return u32::MAX;
            }
            (length.ceil() as u32).div_ceil(BOX_STEP) * BOX_STEP
        }
        DrawnBox {
            width: side(width),
            height: side(height),
        }
    }

    fn max(self, other: DrawnBox) -> DrawnBox {
        DrawnBox {
            width: self.width.max(other.width),
            height: self.height.max(other.height),
        }
    }
}

/// Every way a picture is asked to be drawn, merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Want {
    /// The largest box it is drawn within, whole, at its own proportions (`object-fit: contain`).
    contain: Option<DrawnBox>,
    /// The largest box it is drawn filling, its overflow cut off (`object-fit: cover`).
    cover: Option<DrawnBox>,
    /// Whether it is drawn as large as it is (the gallery's stage, which a zoom enlarges).
    whole: bool,
}

impl Want {
    /// Drawn whole within `width` × `height` device pixels.
    pub fn contain(width: f32, height: f32) -> Want {
        Want {
            contain: Some(DrawnBox::new(width, height)),
            cover: None,
            whole: false,
        }
    }

    /// Drawn filling `width` × `height` device pixels, cropped to them.
    pub fn cover(width: f32, height: f32) -> Want {
        Want {
            contain: None,
            cover: Some(DrawnBox::new(width, height)),
            whole: false,
        }
    }

    /// Drawn at the picture's own size.
    pub fn whole() -> Want {
        Want {
            contain: None,
            cover: None,
            whole: true,
        }
    }

    /// What serves both: each kind of box at the larger of the two.
    pub fn merge(self, other: Want) -> Want {
        let either = |a: Option<DrawnBox>, b: Option<DrawnBox>| match (a, b) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, None) => a,
            (None, b) => b,
        };
        Want {
            contain: either(self.contain, other.contain),
            cover: either(self.cover, other.cover),
            whole: self.whole || other.whole,
        }
    }

    /// The size a picture of `source` pixels is decoded at for this: the smallest that fills
    /// every box asked for at the picture's proportions, never larger than `source`, and with
    /// no side past `largest_side`. Never zero on either side.
    pub fn size(&self, source: (u32, u32), largest_side: u32) -> (u32, u32) {
        let (width, height) = (f64::from(source.0.max(1)), f64::from(source.1.max(1)));
        let mut scale: f64 = if self.whole { 1. } else { 0. };
        if let Some(fit) = self.contain {
            scale = scale.max((f64::from(fit.width) / width).min(f64::from(fit.height) / height));
        }
        if let Some(fill) = self.cover {
            scale = scale.max((f64::from(fill.width) / width).max(f64::from(fill.height) / height));
        }
        let scale = scale
            .min(1.)
            .min(f64::from(largest_side.max(1)) / width.max(height));
        let side =
            |length: f64, whole: u32| ((length * scale).round() as u32).clamp(1, whole.max(1));
        (side(width, source.0), side(height, source.1))
    }

    /// Whether a decoding of `decoded` pixels, of a picture of `source`, serves this without
    /// being drawn larger than it is.
    pub fn covered_by(&self, decoded: (u32, u32), source: (u32, u32), largest_side: u32) -> bool {
        let (width, height) = self.size(source, largest_side);
        decoded.0 >= width && decoded.1 >= height
    }
}

#[cfg(test)]
mod tests {
    use super::{BOX_STEP, Want};

    const LARGEST: u32 = 4096;
    /// A server preview of a 1920×1080 screenshot.
    const PREVIEW: (u32, u32) = (1707, 960);

    #[test]
    fn a_picture_is_decoded_as_large_as_its_box() {
        // A message's picture: no taller than 320, in a column 904 wide.
        assert_eq!(Want::contain(904., 320.).size(PREVIEW, LARGEST), (569, 320));
        // Twice the pixels on a display at twice the scale.
        assert_eq!(
            Want::contain(1808., 640.).size(PREVIEW, LARGEST),
            (1138, 640)
        );
        // A narrow column binds before the height does.
        let narrow = Want::contain(300., 320.).size(PREVIEW, LARGEST);
        assert_eq!(narrow.0, 320, "300 is rounded up to the next step");
        assert_eq!(narrow, (320, 180));
    }

    #[test]
    fn a_picture_is_never_decoded_larger_than_it_is() {
        assert_eq!(
            Want::contain(4000., 4000.).size((200, 100), LARGEST),
            (200, 100)
        );
        assert_eq!(
            Want::cover(4000., 4000.).size((200, 100), LARGEST),
            (200, 100)
        );
        assert_eq!(Want::whole().size((200, 100), LARGEST), (200, 100));
        // A box exactly the picture's size.
        assert_eq!(Want::contain(1707., 960.).size(PREVIEW, LARGEST), PREVIEW);
    }

    #[test]
    fn a_covered_box_is_filled_on_both_sides() {
        // A 32×32 avatar of a wide picture is as tall as the box, and wider.
        assert_eq!(Want::cover(32., 32.).size((512, 256), LARGEST), (64, 32));
        assert_eq!(Want::contain(32., 32.).size((512, 256), LARGEST), (32, 16));
    }

    #[test]
    fn the_largest_side_holds_whatever_is_asked() {
        assert_eq!(Want::whole().size((8192, 100), LARGEST), (4096, 50));
        assert_eq!(Want::whole().size((4096, 100), LARGEST), (4096, 100));
        assert_eq!(Want::whole().size((4097, 100), LARGEST), (4096, 100));
        assert_eq!(
            Want::contain(f32::MAX, f32::INFINITY).size((10_000, 5_000), LARGEST),
            (4096, 2048)
        );
    }

    #[test]
    fn a_box_with_no_room_decodes_a_step() {
        assert_eq!(
            Want::contain(0., 0.).size((640, 640), LARGEST),
            (BOX_STEP, BOX_STEP)
        );
        assert_eq!(
            Want::contain(-5., f32::NAN).size((640, 640), LARGEST),
            (BOX_STEP, BOX_STEP)
        );
        // A picture of no size is taken as one pixel, never divided by.
        assert_eq!(Want::whole().size((0, 0), LARGEST), (1, 1));
        assert_eq!(Want::contain(1., 1.).size((1, 10_000), LARGEST), (1, 32));
    }

    #[test]
    fn boxes_are_rounded_up_to_a_step() {
        // Within a step, one decoding serves; past it, another is made.
        let source = (2000, 2000);
        let decoded = Want::contain(100., 100.).size(source, LARGEST);
        assert_eq!(decoded, (128, 128));
        assert!(Want::contain(128., 128.).covered_by(decoded, source, LARGEST));
        assert!(!Want::contain(129., 129.).covered_by(decoded, source, LARGEST));
    }

    #[test]
    fn a_merge_serves_everything_merged() {
        let inline = Want::contain(904., 320.);
        let thumbnail = Want::cover(56., 56.);
        let both = inline.merge(thumbnail);
        let decoded = both.size(PREVIEW, LARGEST);
        assert!(inline.covered_by(decoded, PREVIEW, LARGEST));
        assert!(thumbnail.covered_by(decoded, PREVIEW, LARGEST));
        assert_eq!(decoded, (569, 320));
        // A larger box of the same kind wins on each side.
        let wider = Want::contain(1000., 100.).merge(Want::contain(100., 1000.));
        assert_eq!(wider.size(PREVIEW, LARGEST), (1024, 576));
        // Whole serves every box.
        let whole = both.merge(Want::whole());
        assert_eq!(whole.size(PREVIEW, LARGEST), PREVIEW);
    }

    #[test]
    fn a_smaller_decoding_does_not_serve_a_larger_box() {
        let small = Want::contain(904., 320.).size(PREVIEW, LARGEST);
        assert!(!Want::contain(1808., 640.).covered_by(small, PREVIEW, LARGEST));
        assert!(!Want::whole().covered_by(small, PREVIEW, LARGEST));
        // The picture's own size serves anything, since nothing is decoded past it.
        assert!(Want::contain(1e9, 1e9).covered_by(PREVIEW, PREVIEW, LARGEST));
        assert!(Want::whole().covered_by(PREVIEW, PREVIEW, LARGEST));
    }
}
