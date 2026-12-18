//! Decodes a picture's file into the frames GPUI draws, fitted to how it is drawn
//! (`aspen_client_core::media::fit`). It keeps and fetches nothing, so it runs wherever there is a
//! thread to spare: a background one natively, the web build's worker in a browser, whose own
//! decoder reads stills there ([`still_size`], [`Decoded::of_still`]). [`Decoded::into_parts`] is
//! how what it decoded crosses back from a worker.

use aspen_client_core::media::fit::Want;
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use image::{
    AnimationDecoder, Delay, DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, Limits,
    RgbaImage,
};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Cursor, Seek};
use std::ops::Range;

/// The longest side a picture is kept at, in pixels; a larger one is scaled down to it once
/// decoded. A side past the GPU's largest texture could not be drawn at all, and 4096 is within
/// what every adapter the renderer runs on offers, while still more than a window shows.
pub const MAX_SIDE: u32 = 4096;

/// The most an animation's frames may take, decoded; past it only its first frame is kept.
pub const MAX_ANIMATION_BYTES: usize = 32 << 20;

/// The longest side of a picture's blurred stand-in, in pixels: drawn at the picture's size, a
/// handful of pixels is a blur that gives nothing of it away.
pub const BLURRED_SIDE: u32 = 12;

/// The most a picture may take while it is decoded.
const MAX_DECODING_BYTES: u64 = 512 << 20;

/// A picture decoded: its frames in the BGRA order GPUI's atlas takes.
pub struct Decoded {
    /// At least one.
    pub frames: Vec<Frame>,
    /// The first frame shrunk to [`BLURRED_SIDE`], drawn where it is hidden as a spoiler.
    pub blurred: Frame,
    /// The picture's own size, turned as its orientation says, before it was fitted.
    pub source: (u32, u32),
}

/// Decodes a picture's file, whatever its media type claims, by what its bytes are, within
/// [`limits`]: its EXIF orientation applied, an animation's frames each kept with its delay, and
/// scaled down to the size `want` asks of it (`Want::size`, within [`MAX_SIDE`]). `None` for
/// anything that is not a picture this build decodes, or past a limit.
pub fn decode(bytes: &[u8], want: Want) -> Option<Decoded> {
    let format = image::guess_format(bytes).ok()?;
    match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(bytes)).ok()?;
            decoder.set_limits(limits()).ok()?;
            animation(decoder, want)
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes)).ok()?;
            decoder.set_limits(limits()).ok()?;
            if decoder.has_animation() {
                decoder
                    .set_background_color(image::Rgba([0, 0, 0, 0]))
                    .ok()?;
                animation(decoder, want)
            } else {
                still(decoder, want)
            }
        }
        ImageFormat::Png => {
            let mut decoder = PngDecoder::new(Cursor::new(bytes)).ok()?;
            decoder.set_limits(limits()).ok()?;
            if decoder.is_apng().ok()? {
                animation(decoder.apng().ok()?, want)
            } else {
                still(decoder, want)
            }
        }
        format => {
            let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
            reader.limits(limits());
            still(reader.into_decoder().ok()?, want)
        }
    }
}

/// `want` as bytes, for [`want_from`] on the other side of a worker.
pub fn want_bytes(want: Want) -> Vec<u8> {
    postcard::to_stdvec(&want).expect("numbers alone, which postcard writes")
}

/// The [`Want`] that [`want_bytes`] wrote.
pub fn want_from(bytes: &[u8]) -> Option<Want> {
    postcard::from_bytes(bytes).ok()
}

/// The limits a picture is decoded within: no side past what is ever drawn after scaling, by
/// more than four times, and the decoder's own allocations.
pub fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE * 4);
    limits.max_image_height = Some(MAX_SIDE * 4);
    limits.max_alloc = Some(MAX_DECODING_BYTES);
    limits
}

/// The size a still picture shows at, where another decoder may read it in [`decode`]'s place:
/// `None` for an animation, whose every frame only [`decode`] gives, for what is past [`limits`],
/// and for what is no picture this build decodes.
pub fn still_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let animated = match image::guess_format(bytes).ok()? {
        ImageFormat::Gif => true,
        ImageFormat::WebP => WebPDecoder::new(Cursor::new(bytes)).ok()?.has_animation(),
        ImageFormat::Png => PngDecoder::new(Cursor::new(bytes)).ok()?.is_apng().ok()?,
        _ => false,
    };
    let (width, height) = (!animated).then(|| measure(Cursor::new(bytes)))??;
    let within = width.max(height) <= MAX_SIDE * 4
        && u64::from(width) * u64::from(height) * 4 <= MAX_DECODING_BYTES;
    within.then_some((width, height))
}

/// The size a picture shows at, turned as its own orientation says, read from its header alone;
/// `None` for what is no picture this build reads.
pub fn measure(file: impl BufRead + Seek) -> Option<(u32, u32)> {
    let mut decoder = ImageReader::new(file)
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    Some(match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (height, width),
        Orientation::NoTransforms
        | Orientation::Rotate180
        | Orientation::FlipHorizontal
        | Orientation::FlipVertical => (width, height),
    })
}

/// A still picture's one frame, fitted.
fn still(mut decoder: impl ImageDecoder, want: Want) -> Option<Decoded> {
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    let image = image.into_rgba8();
    let source = image.dimensions();
    let (width, height) = want.size(source, MAX_SIDE);
    Decoded::new(
        vec![bgra(Frame::new(resized(image, width, height)))],
        source,
    )
}

/// An animation's frames, fitted, or its first alone where all of them would take more than
/// [`MAX_ANIMATION_BYTES`]. A frame that fails to decode is skipped, as GPUI's own decoder does;
/// none decoded is a failure.
fn animation<'a>(decoder: impl AnimationDecoder<'a>, want: Want) -> Option<Decoded> {
    let mut frames = Vec::new();
    let mut bytes = 0;
    let mut source = None;
    for frame in decoder.into_frames() {
        let Ok(frame) = frame else {
            continue;
        };
        let (left, top, delay) = (frame.left(), frame.top(), frame.delay());
        let buffer = frame.into_buffer();
        let canvas = *source.get_or_insert(buffer.dimensions());
        let fitted = want.size(canvas, MAX_SIDE);
        let ratio = |length: u32, fitted: u32, whole: u32| {
            ((f64::from(length) * f64::from(fitted) / f64::from(whole.max(1))).round() as u32)
                .max(1)
        };
        let (width, height) = buffer.dimensions();
        let buffer = resized(
            buffer,
            ratio(width, fitted.0, canvas.0),
            ratio(height, fitted.1, canvas.1),
        );
        let (left, top) = (
            ratio(left, fitted.0, canvas.0).min(left),
            ratio(top, fitted.1, canvas.1).min(top),
        );
        bytes += buffer.as_raw().len();
        if bytes > MAX_ANIMATION_BYTES {
            frames.truncate(1);
            break;
        }
        frames.push(bgra(Frame::from_parts(buffer, left, top, delay)));
    }
    Decoded::new(frames, source?)
}

/// `image` scaled to `width` × `height`, or as it is when it is that size already.
fn resized(image: RgbaImage, width: u32, height: u32) -> RgbaImage {
    if image.dimensions() == (width, height) {
        return image;
    }
    image::imageops::resize(&image, width, height, image::imageops::FilterType::Triangle)
}

/// A frame swapped from RGBA to the BGRA GPUI's atlas takes.
pub fn bgra(mut frame: Frame) -> Frame {
    for pixel in frame.buffer_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    frame
}

/// `first`, already BGRA, shrunk to [`BLURRED_SIDE`] at its proportions.
fn blurred(first: &RgbaImage) -> Frame {
    let (width, height) = first.dimensions();
    let scale = f64::from(BLURRED_SIDE) / f64::from(width.max(height).max(1));
    let (width, height) = (
        ((f64::from(width) * scale).round() as u32).max(1),
        ((f64::from(height) * scale).round() as u32).max(1),
    );
    Frame::new(image::imageops::thumbnail(first, width, height))
}

/// Where a frame lies, for how long it shows, and how large it is: what its pixels do not say.
#[derive(Serialize, Deserialize)]
struct Placed {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    /// Its delay in milliseconds, as a fraction.
    delay: (u32, u32),
}

impl Placed {
    fn of(frame: &Frame) -> Placed {
        let (width, height) = frame.buffer().dimensions();
        Placed {
            left: frame.left(),
            top: frame.top(),
            width,
            height,
            delay: frame.delay().numer_denom_ms(),
        }
    }

    fn frame(&self, pixels: Vec<u8>) -> Option<Frame> {
        Some(Frame::from_parts(
            RgbaImage::from_raw(self.width, self.height, pixels)?,
            self.left,
            self.top,
            Delay::from_numer_denom_ms(self.delay.0, self.delay.1.max(1)),
        ))
    }
}

/// What a [`Decoded`] is but its pixels.
#[derive(Serialize, Deserialize)]
struct Head {
    frames: Vec<Placed>,
    blurred: Placed,
    source: (u32, u32),
}

impl Decoded {
    fn new(frames: Vec<Frame>, source: (u32, u32)) -> Option<Decoded> {
        let blurred = blurred(frames.first()?.buffer());
        Some(Decoded {
            frames,
            blurred,
            source,
        })
    }

    /// A still picture of `source` pixels that another decoder read: `rgba` as it shows, fitted to
    /// `width` × `height`.
    pub fn of_still(width: u32, height: u32, rgba: Vec<u8>, source: (u32, u32)) -> Option<Decoded> {
        let image = RgbaImage::from_raw(width, height, rgba)?;
        Decoded::new(vec![bgra(Frame::new(image))], source)
    }

    /// What its pixels take.
    pub fn bytes(&self) -> usize {
        self.frames
            .iter()
            .chain([&self.blurred])
            .map(|frame| frame.buffer().as_raw().len())
            .sum()
    }

    /// Itself as two runs of bytes, the second its pixels, for [`Decoded::from_parts`].
    pub fn into_parts(self) -> (Vec<u8>, Vec<u8>) {
        let head = Head {
            frames: self.frames.iter().map(Placed::of).collect(),
            blurred: Placed::of(&self.blurred),
            source: self.source,
        };
        let head = postcard::to_stdvec(&head).expect("numbers alone, which postcard writes");
        let mut pixels = Vec::with_capacity(self.bytes());
        for frame in self.frames.into_iter().chain([self.blurred]) {
            pixels.extend_from_slice(frame.buffer().as_raw());
        }
        (head, pixels)
    }

    /// The picture [`Decoded::into_parts`] wrote, whose pixels `pixels` reads a range of, so each
    /// frame is copied once from where they lie. `None` where the two are not what it wrote.
    pub fn from_parts(
        head: &[u8],
        mut pixels: impl FnMut(Range<usize>) -> Option<Vec<u8>>,
    ) -> Option<Decoded> {
        let head: Head = postcard::from_bytes(head).ok()?;
        let mut at = 0;
        let mut read = |placed: &Placed| {
            let end = at + placed.width as usize * placed.height as usize * 4;
            let frame = placed.frame(pixels(at..end)?);
            at = end;
            frame
        };
        let frames = head
            .frames
            .iter()
            .map(&mut read)
            .collect::<Option<Vec<_>>>()?;
        Some(Decoded {
            blurred: read(&head.blurred)?,
            frames,
            source: head.source,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use image::codecs::gif::{GifEncoder, Repeat};

    fn written(image: &RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), format)
            .expect("a picture is written");
        bytes
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut image = RgbaImage::new(width, height);
        image.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        written(&image, ImageFormat::Png)
    }

    fn gif() -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = GifEncoder::new(&mut bytes);
        encoder.set_repeat(Repeat::Infinite).expect("repeats");
        for shade in [0u8, 255] {
            let frame = RgbaImage::from_pixel(400, 200, Rgba([shade, 0, 0, 255]));
            encoder
                .encode_frame(Frame::from_parts(
                    frame,
                    0,
                    0,
                    Delay::from_numer_denom_ms(100, 1),
                ))
                .expect("a frame is written");
        }
        drop(encoder);
        bytes
    }

    fn size(decoded: &Decoded) -> (u32, u32) {
        decoded.frames[0].buffer().dimensions()
    }

    #[test]
    fn a_picture_is_decoded_by_its_bytes_into_bgra() {
        let decoded = decode(&png(3, 2), Want::whole()).expect("a PNG decodes");
        // Red, stored blue first.
        assert_eq!(&decoded.frames[0].buffer().as_raw()[..4], &[0, 0, 255, 255]);
        assert_eq!(size(&decoded), (3, 2));
        assert_eq!(decoded.bytes(), 3 * 2 * 4 + 12 * 8 * 4);
    }

    #[test]
    fn a_picture_past_the_largest_side_is_scaled_down_to_it() {
        let decoded = decode(&png(MAX_SIDE * 2, 10), Want::whole()).expect("a wide PNG decodes");
        assert_eq!(size(&decoded), (MAX_SIDE, 5));
        assert_eq!(decoded.blurred.buffer().width(), BLURRED_SIDE);
    }

    #[test]
    fn what_is_no_picture_is_not_decoded() {
        let whole = png(4, 4);
        let cut_short = &whole[..whole.len() / 2];
        for bytes in [b"not a picture at all".as_slice(), &[], cut_short] {
            assert!(decode(bytes, Want::whole()).is_none());
        }
        assert_eq!(still_size(b"not a picture at all"), None);
    }

    #[test]
    fn a_picture_past_the_decoding_limits_is_refused() {
        // Four times the largest side kept is decoded, and scaled down; past it nothing is.
        let widest = png(MAX_SIDE * 4, 1);
        let decoded = decode(&widest, Want::whole()).expect("the widest decoded");
        assert_eq!(size(&decoded), (MAX_SIDE, 1));
        assert_eq!(still_size(&widest), Some((MAX_SIDE * 4, 1)));
        let wider = png(MAX_SIDE * 4 + 1, 1);
        assert!(decode(&wider, Want::whole()).is_none());
        assert_eq!(still_size(&wider), None);
    }

    #[test]
    fn an_animation_is_fitted_frame_by_frame() {
        let decoded = decode(&gif(), Want::contain(100., 100.)).expect("a GIF decodes");
        assert_eq!(decoded.source, (400, 200));
        // 100 is rounded up to a step of 32: 128 across.
        let sizes: Vec<_> = decoded
            .frames
            .iter()
            .map(|frame| frame.buffer().dimensions())
            .collect();
        assert_eq!(sizes, [(128, 64), (128, 64)]);
    }

    /// An animation is left to [`decode`], which alone gives every frame.
    #[test]
    fn only_a_still_picture_is_given_a_size_to_read_it_by() {
        assert_eq!(still_size(&png(30, 20)), Some((30, 20)));
        let image = RgbaImage::new(30, 20);
        assert_eq!(
            still_size(&written(&image, ImageFormat::WebP)),
            Some((30, 20))
        );
        assert_eq!(still_size(&gif()), None);
    }

    #[test]
    fn a_picture_comes_out_of_its_parts_as_it_went_in() {
        let decoded = decode(&gif(), Want::contain(100., 100.)).expect("a GIF decodes");
        let was: Vec<_> = decoded.frames.clone();
        let (blurred, source) = (decoded.blurred.clone(), decoded.source);
        let (head, pixels) = decoded.into_parts();
        let want = Want::cover(40., 50.).merge(Want::whole());
        assert_eq!(want_from(&want_bytes(want)), Some(want));
        let read = |bytes: &[u8], range: Range<usize>| bytes.get(range).map(<[u8]>::to_vec);

        let back = Decoded::from_parts(&head, |range| read(&pixels, range)).expect("it reads back");
        assert_eq!(back.source, source);
        assert_eq!(back.frames.len(), was.len());
        for (back, was) in back
            .frames
            .iter()
            .zip(&was)
            .chain([(&back.blurred, &blurred)])
        {
            assert_eq!(back.buffer(), was.buffer());
            assert_eq!(back.delay(), was.delay());
            assert_eq!((back.left(), back.top()), (was.left(), was.top()));
        }

        let short = &pixels[..pixels.len() - 1];
        assert!(Decoded::from_parts(&head, |range| read(short, range)).is_none());
        assert!(Decoded::from_parts(&head[..2], |range| read(&pixels, range)).is_none());
    }
}
