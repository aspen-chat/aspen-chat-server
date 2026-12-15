//! What a message's files and pictures are drawn from: pictures read from a deployment's storage
//! and decoded off the UI thread, and text files' first lines (`aspen_client_core::media::text`),
//! each read once however many messages show it and kept within a bound.
//!
//! Every address handed here has passed `aspen_client_core::safe_url::media_url`; nothing is
//! read from wherever a message points. Pictures are read without credentials, as a browser's
//! `<img>` reads them, through the same `Io` the client's requests go through. A picture on this
//! device, a file the caller is sending, is held under an address of its own (`hold_local`) and
//! read from its bytes, until it is let go.

use aspen_client_core::media::text::{Heads, TextHead};
use aspen_client_core::net::{FileBody, MediaReader, Runtime, backoff};
use aspen_client_core::sync::PictureSize;
use aspen_client_io::Io;
use gpui_kit::*;
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, Limits, RgbaImage};
use indexmap::IndexMap;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// The most of a picture's file that is read. A picture past it is shown by its preview where it
/// has one, and is otherwise unavailable: a deployment takes attachments up to 256 MiB, and
/// holding one that size to decode it would be more than a picture in a message is worth.
const MAX_PICTURE_BYTES: usize = 64 << 20;

/// The longest side a picture is kept at, in pixels; a larger one is scaled down to it once
/// decoded. A side past the GPU's largest texture could not be drawn at all, and 4096 is within
/// what every adapter the renderer runs on offers, while still more than a window shows.
const MAX_SIDE: u32 = 4096;

/// The most an animation's frames may take, decoded; past it only its first frame is kept.
const MAX_ANIMATION_BYTES: usize = 96 << 20;

/// The most every kept picture may take together, decoded, before the least recently drawn are
/// let go (and given back from the GPU's atlas).
const KEPT_BYTES: usize = 256 << 20;

/// The most pictures, failures included, that are remembered at once.
const KEPT_PICTURES: usize = 1024;

/// A picture or text file that could not be read is read again when next drawn after a wait
/// anywhere within this, doubling with each failure in a row up to [`RETRY_CAP`]
/// (`net::backoff`): one that went unanswered may come the next time, while trying again on every
/// frame drawn would only hammer a connection that is down, and every reader of a storage that
/// failed at one moment would come back at one moment. A file storage refused, or that is no
/// picture, likely fails the same way again, which the growing wait makes cheap.
const RETRY_BASE: Duration = Duration::from_secs(30);
/// The longest a failed picture or text file waits to be read again.
const RETRY_CAP: Duration = Duration::from_secs(10 * 60);

/// The most text files whose first lines are on their way or failed that are remembered at
/// once; past it the oldest failures are forgotten, and read again when next drawn.
const KEPT_HEAD_FAILURES: usize = 1024;

/// What the addresses of pictures on this device begin with; no deployment's can.
const LOCAL_SCHEME: &str = "aspen-local:";

/// The longest side of a picture's blurred stand-in, in pixels: drawn at the picture's size, a
/// handful of pixels is a blur that gives nothing of it away.
const BLURRED_SIDE: u32 = 12;

/// A picture as it stands.
#[derive(Clone)]
pub enum Seen {
    Reading,
    Ready(Arc<RenderImage>),
    /// It could not be read or decoded.
    Failed,
}

/// Told when a picture or a text file's lines have been read, by its address, whether or not
/// the read succeeded, so whatever drew it while it was on its way draws it afresh.
#[derive(Debug, Clone)]
pub struct Arrived(pub String);

/// What views subscribe to for [`Arrived`].
pub struct Arrivals;

impl EventEmitter<Arrived> for Arrivals {}

/// A picture kept, or why it is not: `failures` counts the reads of it that failed in a row.
enum Slot {
    Reading,
    Ready(Decoded),
    /// Its last read failed, and it waits to be read again.
    Failed {
        failures: u32,
    },
    /// Its last read failed, and it is read again when next drawn.
    Due {
        failures: u32,
    },
}

struct Decoded {
    image: Arc<RenderImage>,
    blurred: Arc<RenderImage>,
    /// What its frames take, decoded, the blurred one's included.
    bytes: usize,
}

/// The pictures and text files' lines every view in the app reads, one for the whole app.
pub struct Media {
    /// The platform's, which files the app makes are saved through.
    io: Io,
    reader: Rc<dyn MediaReader>,
    /// Spreads the waits before a failed read is tried again.
    runtime: Rc<dyn Runtime>,
    /// By address, the least recently drawn first.
    pictures: Rc<RefCell<IndexMap<String, Slot>>>,
    heads: Rc<Heads>,
    /// Text files whose lines are on their way or could not be read, the oldest first, within
    /// [`KEPT_HEAD_FAILURES`]; those read are kept by `heads`.
    asked_heads: Rc<RefCell<IndexMap<String, HeadSlot>>>,
    /// The files on this device pictures are read from, by the address each is held under.
    locals: Rc<RefCell<HashMap<String, FileBody>>>,
    next_local: Cell<u64>,
    arrivals: Entity<Arrivals>,
}

impl Global for Media {}

impl Media {
    /// Makes the app's `Media` when there is none yet.
    pub fn install(io: &Io, cx: &mut App) {
        if cx.has_global::<Media>() {
            return;
        }
        let reader: Rc<dyn MediaReader> = Rc::new(io.clone());
        let media = Media {
            heads: Rc::new(Heads::new(reader.clone())),
            reader,
            runtime: Rc::new(io.clone()),
            pictures: Rc::default(),
            asked_heads: Rc::default(),
            locals: Rc::default(),
            next_local: Cell::new(0),
            arrivals: cx.new(|_| Arrivals),
            io: io.clone(),
        };
        cx.set_global(media);
    }

    pub fn global(cx: &App) -> &Media {
        cx.global::<Media>()
    }

    pub fn io(&self) -> &Io {
        &self.io
    }

    /// What files are read from storage through.
    pub fn reader(&self) -> Rc<dyn MediaReader> {
        self.reader.clone()
    }

    pub fn arrivals(&self) -> &Entity<Arrivals> {
        &self.arrivals
    }

    /// The picture at `url` as it stands, without reading it: `None` when it was never asked for,
    /// or has been let go.
    pub fn held(&self, url: &str) -> Option<Seen> {
        self.pictures.borrow().get(url).map(|slot| match slot {
            Slot::Reading => Seen::Reading,
            Slot::Ready(decoded) => Seen::Ready(decoded.image.clone()),
            Slot::Failed { .. } | Slot::Due { .. } => Seen::Failed,
        })
    }

    /// The picture at `url`, read now unless it is kept or on its way.
    pub fn picture(&self, url: &str, cx: &App) -> Seen {
        self.seen(url, cx, |decoded| decoded.image.clone())
    }

    /// A blurred stand-in for the picture at `url`, drawn where the picture is a spoiler not yet
    /// revealed: the picture's colours with nothing of it legible.
    pub fn blurred(&self, url: &str, cx: &App) -> Seen {
        self.seen(url, cx, |decoded| decoded.blurred.clone())
    }

    fn seen(&self, url: &str, cx: &App, of: impl Fn(&Decoded) -> Arc<RenderImage>) -> Seen {
        let mut pictures = self.pictures.borrow_mut();
        let failures = match pictures.get_index_of(url) {
            Some(at) => {
                let last = pictures.len() - 1;
                pictures.move_index(at, last);
                match &pictures[last] {
                    Slot::Reading => return Seen::Reading,
                    Slot::Ready(decoded) => return Seen::Ready(of(decoded)),
                    Slot::Failed { .. } => return Seen::Failed,
                    Slot::Due { failures } => *failures,
                }
            }
            None => 0,
        };
        pictures.insert(url.to_owned(), Slot::Reading);
        drop(pictures);
        self.read(url.to_owned(), failures, cx);
        Seen::Reading
    }

    /// Holds the picture in `body`, a file on this device, under an address of its own, which
    /// `picture`, `blurred`, and the gallery read as any other until `release_local` lets it go.
    pub fn hold_local(&self, body: FileBody) -> String {
        let next = self.next_local.get() + 1;
        self.next_local.set(next);
        let url = format!("{LOCAL_SCHEME}{next}");
        self.locals.borrow_mut().insert(url.clone(), body);
        url
    }

    /// Lets go of a picture `hold_local` held, and of what was decoded of it.
    pub fn release_local(url: &str, cx: &mut App) {
        let media = Media::global(cx);
        media.locals.borrow_mut().remove(url);
        let released = media.pictures.borrow_mut().shift_remove(url);
        if let Some(Slot::Ready(decoded)) = released {
            cx.drop_image(decoded.image, None);
            cx.drop_image(decoded.blurred, None);
        }
    }

    /// Whether `url` names a picture on this device, which has no address anywhere else.
    pub fn is_local(url: &str) -> bool {
        url.starts_with(LOCAL_SCHEME)
    }

    /// Reads the picture at `url`, whose reads have failed `failures` times in a row.
    fn read(&self, url: String, failures: u32, cx: &App) {
        let (reader, pictures, arrivals) = (
            self.reader.clone(),
            self.pictures.clone(),
            self.arrivals.clone(),
        );
        let wait = backoff(RETRY_BASE, RETRY_CAP, failures, self.runtime.random());
        let local = self.locals.borrow().get(&url).cloned();
        let background = cx.background_executor().clone();
        cx.spawn(async move |cx| {
            if let Some(body) = local {
                let decoded = background
                    .spawn(async move { read_local(&body).and_then(|bytes| decode(&bytes)) })
                    .await;
                // A file on this device that is no picture stays failed: unlike storage's
                // answer, it will not be different the next time.
                cx.update(|cx| settle(&pictures, &arrivals, &url, decoded, failures, cx));
                return;
            }
            let read = reader
                .read_media(url.clone(), MAX_PICTURE_BYTES, Box::new(|_| false))
                .await;
            let decoded = match read {
                Ok(read) if read.is_success() && read.complete => {
                    background.spawn(async move { decode(&read.body) }).await
                }
                Ok(read) => {
                    log::debug!(
                        "a picture was not read: status {}, whole {}",
                        read.status,
                        read.complete
                    );
                    None
                }
                Err(_) => None,
            };
            let failed = decoded.is_none();
            cx.update(|cx| settle(&pictures, &arrivals, &url, decoded, failures, cx));
            if failed {
                background.timer(wait).await;
                let mut pictures = pictures.borrow_mut();
                if let Some(slot) = pictures.get_mut(&url)
                    && let Slot::Failed { failures } = *slot
                {
                    *slot = Slot::Due { failures };
                }
            }
        })
        .detach();
    }

    /// The first lines of the text file at `url`, when they have been read; asks for them
    /// otherwise, telling [`Arrived`] when they come or cannot be read.
    pub fn text_head(&self, url: &str, mime_type: &str, cx: &App) -> Head {
        if let Some(head) = self.heads.kept(url) {
            return Head::Read(head);
        }
        let mut asked = self.asked_heads.borrow_mut();
        let failures = match asked.get(url) {
            Some(HeadSlot::Reading) => return Head::Reading,
            Some(HeadSlot::Failed { .. }) => return Head::Failed,
            Some(HeadSlot::Due { failures }) => *failures,
            None => 0,
        };
        asked.insert(url.to_owned(), HeadSlot::Reading);
        drop(asked);
        let wait = backoff(RETRY_BASE, RETRY_CAP, failures, self.runtime.random());
        let read = self.heads.head(url, mime_type);
        let (url, arrivals, asked) = (
            url.to_owned(),
            self.arrivals.clone(),
            self.asked_heads.clone(),
        );
        let background = cx.background_executor().clone();
        cx.spawn(async move |cx| {
            let failed = match read.await {
                Ok(_) => {
                    asked.borrow_mut().shift_remove(&url);
                    false
                }
                Err(failure) => {
                    log::debug!("a text file's first lines were not read: {failure:?}");
                    let mut asked = asked.borrow_mut();
                    // Kept last, as the newest, unless it was forgotten while on its way.
                    if asked.shift_remove(&url).is_some() {
                        asked.insert(
                            url.clone(),
                            HeadSlot::Failed {
                                failures: failures + 1,
                            },
                        );
                        forget_oldest_failures(&mut asked);
                    }
                    true
                }
            };
            cx.update(|cx| arrivals.update(cx, |_, cx| cx.emit(Arrived(url.clone()))));
            if failed {
                background.timer(wait).await;
                let mut asked = asked.borrow_mut();
                if let Some(slot) = asked.get_mut(&url)
                    && let HeadSlot::Failed { failures } = *slot
                {
                    *slot = HeadSlot::Due { failures };
                }
            }
        })
        .detach();
        Head::Reading
    }
}

/// The files each row of a list drew while they were on their way, so the row is laid out
/// again when [`Arrived`] says one has come. Only the rows the list holds are kept.
#[derive(Default)]
pub struct Waits(RefCell<HashMap<String, Vec<aspen_wire::MessageId>>>);

impl Waits {
    /// Notes that `message`'s row drew the file at `url` while it was on its way.
    pub fn wait(&self, url: &str, message: aspen_wire::MessageId) {
        let mut waits = self.0.borrow_mut();
        let rows = waits.entry(url.to_owned()).or_default();
        if !rows.contains(&message) {
            rows.push(message);
        }
    }

    /// The rows that drew the file at `url` while it was on its way, forgetting them.
    pub fn arrived(&self, url: &str) -> Vec<aspen_wire::MessageId> {
        self.0.borrow_mut().remove(url).unwrap_or_default()
    }

    /// Forgets the rows of messages `held` does not keep.
    pub fn retain(&self, held: impl Fn(&aspen_wire::MessageId) -> bool) {
        let mut waits = self.0.borrow_mut();
        for rows in waits.values_mut() {
            rows.retain(&held);
        }
        waits.retain(|_, rows| !rows.is_empty());
    }
}

/// A text file's first lines as they stand.
pub enum Head {
    Reading,
    Read(TextHead),
    /// Storage would not give them, or the file turned out not to be text.
    Failed,
}

/// A text file's first lines not read yet: `failures` counts the reads of them that failed in a
/// row.
enum HeadSlot {
    Reading,
    /// The last read failed, and they wait to be read again.
    Failed {
        failures: u32,
    },
    /// The last read failed, and they are read again when next drawn.
    Due {
        failures: u32,
    },
}

/// Forgets the oldest failures past [`KEPT_HEAD_FAILURES`]; a read on its way is never
/// forgotten, since what it was asked for waits on it.
fn forget_oldest_failures(asked: &mut IndexMap<String, HeadSlot>) {
    let mut at = 0;
    while asked.len() > KEPT_HEAD_FAILURES && at < asked.len() {
        match asked[at] {
            HeadSlot::Reading => at += 1,
            HeadSlot::Failed { .. } | HeadSlot::Due { .. } => {
                asked.shift_remove_index(at);
            }
        }
    }
}

/// Keeps what was decoded of the picture at `url`, or that it failed once more after
/// `failures`, and tells whoever drew it meanwhile; nothing when it was let go meanwhile, since
/// what it was read for has gone too.
fn settle(
    pictures: &RefCell<IndexMap<String, Slot>>,
    arrivals: &Entity<Arrivals>,
    url: &str,
    decoded: Option<Decoded>,
    failures: u32,
    cx: &mut App,
) {
    let evicted = {
        let mut pictures = pictures.borrow_mut();
        if !pictures.contains_key(url) {
            return;
        }
        let slot = decoded.map_or(
            Slot::Failed {
                failures: failures + 1,
            },
            Slot::Ready,
        );
        pictures.insert(url.to_owned(), slot);
        keep_within(&mut pictures)
    };
    for decoded in evicted {
        cx.drop_image(decoded.image, None);
        cx.drop_image(decoded.blurred, None);
    }
    arrivals.update(cx, |_, cx| cx.emit(Arrived(url.to_owned())));
}

/// Lets go of the least recently drawn pictures until what is kept is within [`KEPT_BYTES`] and
/// [`KEPT_PICTURES`], never one still being read, and gives back what was let go so its images
/// can leave the GPU's atlas too.
fn keep_within(pictures: &mut IndexMap<String, Slot>) -> Vec<Decoded> {
    let mut held: usize = pictures
        .values()
        .map(|slot| match slot {
            Slot::Ready(decoded) => decoded.bytes,
            Slot::Reading | Slot::Failed { .. } | Slot::Due { .. } => 0,
        })
        .sum();
    let mut evicted = Vec::new();
    let mut at = 0;
    // The newest is the one just kept, never let go for its own sake.
    while at + 1 < pictures.len() && (held > KEPT_BYTES || pictures.len() > KEPT_PICTURES) {
        match pictures[at] {
            Slot::Reading => at += 1,
            Slot::Ready(_) | Slot::Failed { .. } | Slot::Due { .. } => {
                if let Some((_, Slot::Ready(decoded))) = pictures.shift_remove_index(at) {
                    held -= decoded.bytes;
                    evicted.push(decoded);
                }
            }
        }
    }
    evicted
}

/// The bytes of a picture on this device, within [`MAX_PICTURE_BYTES`].
fn read_local(body: &FileBody) -> Option<Arc<[u8]>> {
    match body {
        FileBody::Bytes(bytes) => (bytes.len() <= MAX_PICTURE_BYTES).then(|| bytes.clone()),
        #[cfg(not(target_family = "wasm"))]
        FileBody::Path(path) => {
            use std::io::Read as _;
            let file = std::fs::File::open(path).ok()?;
            let mut bytes = Vec::new();
            file.take(MAX_PICTURE_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            (bytes.len() <= MAX_PICTURE_BYTES).then(|| bytes.into())
        }
    }
}

/// The size a picture on this device shows at, turned as its own orientation says, read from
/// its header alone; `None` for what is no picture this build reads. It reads the disk, so it
/// is called off the UI thread.
pub fn measure(body: &FileBody) -> Option<PictureSize> {
    fn measured<R: std::io::BufRead + std::io::Seek>(reader: R) -> Option<PictureSize> {
        use image::metadata::Orientation;
        let mut decoder = image::ImageReader::new(reader)
            .with_guessed_format()
            .ok()?
            .into_decoder()
            .ok()?;
        let (width, height) = decoder.dimensions();
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let turned = match orientation {
            Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH => true,
            Orientation::NoTransforms
            | Orientation::Rotate180
            | Orientation::FlipHorizontal
            | Orientation::FlipVertical => false,
        };
        let (width, height) = if turned {
            (height, width)
        } else {
            (width, height)
        };
        Some(PictureSize { width, height })
    }
    match body {
        FileBody::Bytes(bytes) => measured(Cursor::new(&bytes[..])),
        #[cfg(not(target_family = "wasm"))]
        FileBody::Path(path) => measured(std::io::BufReader::new(std::fs::File::open(path).ok()?)),
    }
}

/// Decodes a picture's file, whatever its media type claims, by what its bytes are, within
/// limits: its EXIF orientation applied, an animation's frames each kept with its delay, scaled
/// down to [`MAX_SIDE`], and swapped to the BGRA order GPUI draws. `None` for anything that is
/// not a picture this build decodes, or past a limit.
fn decode(bytes: &[u8]) -> Option<Decoded> {
    let format = image::guess_format(bytes).ok()?;
    let frames = match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(bytes)).ok()?;
            decoder.set_limits(limits()).ok()?;
            animation(decoder)
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes)).ok()?;
            decoder.set_limits(limits()).ok()?;
            if decoder.has_animation() {
                decoder
                    .set_background_color(image::Rgba([0, 0, 0, 0]))
                    .ok()?;
                animation(decoder)
            } else {
                still(decoder)
            }
        }
        ImageFormat::Png => {
            let mut decoder = PngDecoder::new(Cursor::new(bytes)).ok()?;
            decoder.set_limits(limits()).ok()?;
            if decoder.is_apng().ok()? {
                animation(decoder.apng().ok()?)
            } else {
                still(decoder)
            }
        }
        format => {
            let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
            reader.limits(limits());
            still(reader.into_decoder().ok()?)
        }
    }?;
    let blurred = blurred(frames.first()?.buffer());
    let bytes = frames
        .iter()
        .map(|frame| frame.buffer().as_raw().len())
        .sum::<usize>()
        + blurred.buffer().as_raw().len();
    Some(Decoded {
        image: Arc::new(RenderImage::new(frames)),
        blurred: Arc::new(RenderImage::new(vec![blurred])),
        bytes,
    })
}

/// The limits a picture is decoded within: no side past what is ever drawn after scaling, by
/// more than four times, and the decoder's own allocations within the animation's budget.
pub(crate) fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE * 4);
    limits.max_image_height = Some(MAX_SIDE * 4);
    limits.max_alloc = Some(512 << 20);
    limits
}

fn still(decoder: impl ImageDecoder) -> Option<Vec<Frame>> {
    let mut decoder = decoder;
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    Some(vec![bgra(Frame::new(fitted(image.into_rgba8())))])
}

/// An animation's frames, or its first alone where all of them would take more than
/// [`MAX_ANIMATION_BYTES`]. A frame that fails to decode is skipped, as GPUI's own decoder does;
/// none decoded is a failure.
fn animation<'a>(decoder: impl AnimationDecoder<'a>) -> Option<Vec<Frame>> {
    let mut frames = Vec::new();
    let mut bytes = 0;
    for frame in decoder.into_frames() {
        let Ok(frame) = frame else {
            continue;
        };
        let (left, top, delay) = (frame.left(), frame.top(), frame.delay());
        let buffer = fitted(frame.into_buffer());
        bytes += buffer.as_raw().len();
        if bytes > MAX_ANIMATION_BYTES {
            frames.truncate(1);
            break;
        }
        frames.push(bgra(Frame::from_parts(buffer, left, top, delay)));
    }
    (!frames.is_empty()).then_some(frames)
}

/// `image` scaled down to fit [`MAX_SIDE`] at its own proportions, or as it is when it does.
fn fitted(image: RgbaImage) -> RgbaImage {
    let (width, height) = image.dimensions();
    if width <= MAX_SIDE && height <= MAX_SIDE {
        return image;
    }
    let scale = f64::from(MAX_SIDE) / f64::from(width.max(height));
    let (width, height) = (
        ((f64::from(width) * scale).round() as u32).max(1),
        ((f64::from(height) * scale).round() as u32).max(1),
    );
    image::imageops::resize(&image, width, height, image::imageops::FilterType::Triangle)
}

/// A frame swapped from RGBA to the BGRA GPUI's atlas takes.
pub(crate) fn bgra(mut frame: Frame) -> Frame {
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

#[cfg(test)]
mod tests {
    use super::{BLURRED_SIDE, MAX_SIDE, decode};
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut image = RgbaImage::new(width, height);
        image.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("a PNG is written");
        bytes
    }

    #[test]
    fn a_picture_is_decoded_by_its_bytes_into_bgra() {
        let decoded = decode(&png(3, 2)).expect("a PNG decodes");
        let frame = decoded.image.as_bytes(0).expect("one frame");
        // Red, stored blue first.
        assert_eq!(&frame[..4], &[0, 0, 255, 255]);
        let size = decoded.image.size(0);
        assert_eq!((size.width.0, size.height.0), (3, 2));
        assert!(decoded.bytes >= 3 * 2 * 4);
    }

    #[test]
    fn a_picture_past_the_largest_side_is_scaled_down_to_it() {
        let decoded = decode(&png(MAX_SIDE * 2, 10)).expect("a wide PNG decodes");
        let size = decoded.image.size(0);
        assert_eq!(size.width.0, MAX_SIDE as i32);
        assert_eq!(size.height.0, 5);
        let blurred = decoded.blurred.size(0);
        assert_eq!(blurred.width.0, BLURRED_SIDE as i32);
    }

    #[test]
    fn what_is_no_picture_is_not_decoded() {
        assert!(decode(b"not a picture at all").is_none());
        assert!(decode(&[]).is_none());
        // A PNG cut short.
        let whole = png(4, 4);
        assert!(decode(&whole[..whole.len() / 2]).is_none());
    }

    #[test]
    fn a_picture_past_the_decoding_limits_is_refused() {
        // Four times the largest side kept is decoded, and scaled down; past it nothing is.
        let widest = decode(&png(MAX_SIDE * 4, 1)).expect("the widest decoded");
        assert_eq!(widest.image.size(0).width.0, MAX_SIDE as i32);
        assert!(decode(&png(MAX_SIDE * 4 + 1, 1)).is_none());
    }
}
