//! A decoded picture made what GPUI draws: BGRA, at the size it is drawn, so a large video costs
//! no more to show than the room it is shown in. The planes are scaled before they are made
//! colours, which is a quarter of the work of scaling the colours.

use crate::video::{Image, Matrix, Planes};
use fast_image_resize::images::{Image as Buffer, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use yuv::{YuvBiPlanarImage, YuvConversionMode, YuvPlanarImage, YuvRange, YuvStandardMatrix};

/// A picture ready to draw.
#[derive(Clone, PartialEq)]
pub struct Picture {
    /// When it is shown, in seconds from the start of the file.
    pub at: f64,
    pub width: u32,
    pub height: u32,
    /// Its pixels, four bytes each, blue first, row after row with no gap.
    pub bgra: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("at", &self.at)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// The size to draw a picture of `width` by `height` at within `room`, keeping its shape and
/// never larger than it is; even, as the planes of colour are half of it.
pub fn fitted(width: u32, height: u32, room: (u32, u32)) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0);
    }
    let scale = (f64::from(room.0) / f64::from(width))
        .min(f64::from(room.1) / f64::from(height))
        .min(1.0);
    let even = |value: f64| ((value / 2.0).round() as u32 * 2).max(2);
    (
        even(f64::from(width) * scale),
        even(f64::from(height) * scale),
    )
}

/// Makes pictures, keeping what scaling them needs between them.
#[derive(Default)]
pub struct Painter {
    resizer: Resizer,
}

impl Painter {
    /// `image`, shown `at` seconds in, made BGRA at `size` (from [`fitted`]).
    pub fn paint(&mut self, image: &Image, at: f64, size: (u32, u32)) -> Result<Picture, String> {
        let (width, height) = size;
        let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
        let (source_chroma_width, source_chroma_height) =
            (image.width.div_ceil(2), image.height.div_ceil(2));
        let same = (width, height) == (image.width, image.height);
        let range = if image.color.full_range {
            YuvRange::Full
        } else {
            YuvRange::Limited
        };
        let matrix = match image.color.matrix {
            Matrix::Bt601 => YuvStandardMatrix::Bt601,
            Matrix::Bt709 => YuvStandardMatrix::Bt709,
            Matrix::Bt2020 => YuvStandardMatrix::Bt2020,
        };
        let mut bgra = vec![0u8; width as usize * height as usize * 4];
        match &image.planes {
            Planes::I420 {
                y,
                y_stride,
                u,
                u_stride,
                v,
                v_stride,
            } => {
                let scaled;
                let (y, y_stride, u, u_stride, v, v_stride) = if same {
                    (
                        y.as_slice(),
                        *y_stride,
                        u.as_slice(),
                        *u_stride,
                        v.as_slice(),
                        *v_stride,
                    )
                } else {
                    scaled = (
                        self.scale(
                            y,
                            *y_stride,
                            (image.width, image.height),
                            (width, height),
                            1,
                        )?,
                        self.scale(
                            u,
                            *u_stride,
                            (source_chroma_width, source_chroma_height),
                            (chroma_width, chroma_height),
                            1,
                        )?,
                        self.scale(
                            v,
                            *v_stride,
                            (source_chroma_width, source_chroma_height),
                            (chroma_width, chroma_height),
                            1,
                        )?,
                    );
                    (
                        scaled.0.as_slice(),
                        width as usize,
                        scaled.1.as_slice(),
                        chroma_width as usize,
                        scaled.2.as_slice(),
                        chroma_width as usize,
                    )
                };
                let planar = YuvPlanarImage {
                    y_plane: y,
                    y_stride: y_stride as u32,
                    u_plane: u,
                    u_stride: u_stride as u32,
                    v_plane: v,
                    v_stride: v_stride as u32,
                    width,
                    height,
                };
                yuv::yuv420_to_bgra(&planar, &mut bgra, width * 4, range, matrix)
                    .map_err(|error| format!("the picture's colours: {error:?}"))?;
            }
            Planes::Nv12 {
                y,
                y_stride,
                uv,
                uv_stride,
            } => {
                let scaled;
                let (y, y_stride, uv, uv_stride) = if same {
                    (y.as_slice(), *y_stride, uv.as_slice(), *uv_stride)
                } else {
                    scaled = (
                        self.scale(
                            y,
                            *y_stride,
                            (image.width, image.height),
                            (width, height),
                            1,
                        )?,
                        self.scale(
                            uv,
                            *uv_stride,
                            (source_chroma_width, source_chroma_height),
                            (chroma_width, chroma_height),
                            2,
                        )?,
                    );
                    (
                        scaled.0.as_slice(),
                        width as usize,
                        scaled.1.as_slice(),
                        chroma_width as usize * 2,
                    )
                };
                let biplanar = YuvBiPlanarImage {
                    y_plane: y,
                    y_stride: y_stride as u32,
                    uv_plane: uv,
                    uv_stride: uv_stride as u32,
                    width,
                    height,
                };
                yuv::yuv_nv12_to_bgra(
                    &biplanar,
                    &mut bgra,
                    width * 4,
                    range,
                    matrix,
                    YuvConversionMode::Balanced,
                )
                .map_err(|error| format!("the picture's colours: {error:?}"))?;
            }
        }
        Ok(Picture {
            at,
            width,
            height,
            bgra,
        })
    }

    /// One plane of `channels` bytes a sample, `from` its size `to` another, its rows made
    /// contiguous.
    fn scale(
        &mut self,
        plane: &[u8],
        stride: usize,
        from: (u32, u32),
        to: (u32, u32),
        channels: usize,
    ) -> Result<Vec<u8>, String> {
        let row = from.0 as usize * channels;
        let rows = from.1 as usize;
        let contiguous;
        let source = if stride == row {
            plane
                .get(..row * rows)
                .ok_or("a plane shorter than its size")?
        } else {
            let mut packed = Vec::with_capacity(row * rows);
            for at in 0..rows {
                packed.extend_from_slice(
                    plane
                        .get(at * stride..at * stride + row)
                        .ok_or("a plane shorter than its size")?,
                );
            }
            contiguous = packed;
            contiguous.as_slice()
        };
        let pixel_type = if channels == 2 {
            PixelType::U8x2
        } else {
            PixelType::U8
        };
        let source = ImageRef::new(from.0, from.1, source, pixel_type)
            .map_err(|error| format!("a plane: {error}"))?;
        let mut scaled = Buffer::new(to.0, to.1, pixel_type);
        self.resizer
            .resize(
                &source,
                &mut scaled,
                &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear)),
            )
            .map_err(|error| format!("scaling a plane: {error}"))?;
        Ok(scaled.into_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::Color;

    fn grey(width: u32, height: u32, level: u8) -> Image {
        let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
        Image {
            pts: 0,
            width,
            height,
            planes: Planes::I420 {
                y: vec![level; (width * height) as usize],
                y_stride: width as usize,
                u: vec![128; (chroma_width * chroma_height) as usize],
                u_stride: chroma_width as usize,
                v: vec![128; (chroma_width * chroma_height) as usize],
                v_stride: chroma_width as usize,
            },
            color: Color::guessed(height),
        }
    }

    #[test]
    fn a_picture_fits_its_room_keeping_its_shape() {
        assert_eq!(fitted(1920, 1080, (640, 640)), (640, 360));
        assert_eq!(fitted(1080, 1920, (640, 320)), (180, 320));
        // Never larger than it is.
        assert_eq!(fitted(64, 48, (640, 640)), (64, 48));
    }

    #[test]
    fn white_and_black_come_out_white_and_black() {
        let mut painter = Painter::default();
        for (level, expected) in [(235u8, 255u8), (16, 0)] {
            let picture = painter.paint(&grey(64, 48, level), 1.5, (32, 24)).unwrap();
            assert_eq!((picture.width, picture.height, picture.at), (32, 24, 1.5));
            assert_eq!(picture.bgra.len(), 32 * 24 * 4);
            for pixel in picture.bgra.chunks(4) {
                for channel in &pixel[..3] {
                    assert!(channel.abs_diff(expected) <= 2, "{pixel:?}");
                }
                assert_eq!(pixel[3], 255);
            }
        }
    }

    #[test]
    fn interleaved_colour_paints_as_planar_does() {
        let mut painter = Painter::default();
        let planar = grey(16, 16, 180);
        let Planes::I420 { y, .. } = &planar.planes else {
            unreachable!()
        };
        let nv12 = Image {
            planes: Planes::Nv12 {
                y: y.clone(),
                y_stride: 16,
                uv: vec![128; 8 * 8 * 2],
                uv_stride: 16,
            },
            ..planar.clone()
        };
        let a = painter.paint(&planar, 0.0, (8, 8)).unwrap();
        let b = painter.paint(&nv12, 0.0, (8, 8)).unwrap();
        for (a, b) in a.bgra.iter().zip(&b.bgra) {
            assert!(a.abs_diff(*b) <= 2);
        }
    }
}
