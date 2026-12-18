//! What a message's files and pictures are drawn from: pictures read from a deployment's storage
//! and decoded off the UI thread, and text files' first lines (`aspen_client_core::media::text`),
//! each read once however many messages show it and kept within a bound.
//!
//! Every address handed here has passed `aspen_client_core::safe_url::media_url`; nothing is
//! read from wherever a message points. Pictures are read without credentials, as a browser's
//! `<img>` reads them, through the same `Io` the client's requests go through. A picture on this
//! device, a file the caller is sending, is held under an address of its own (`hold_local`) and
//! read from its bytes, until it is let go.

use aspen_client_core::media::fit::Want;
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

/// The most an animation's frames may take, decoded; past it only its first frame is kept. Half
/// of [`KEPT_BYTES`], so two of the largest on screen at once fit together rather than each
/// letting the other go as it is drawn.
const MAX_ANIMATION_BYTES: usize = KEPT_BYTES / 2;

/// The most every kept picture may take together, decoded, before the least recently drawn are
/// let go (and given back from the GPU's atlas). A picture scrolled back to past it is fetched
/// again, since nothing is kept on disk.
const KEPT_BYTES: usize = 64 << 20;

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

/// How a picture is drawn, in logical lengths. A picture is decoded as large as the place that
/// draws it, at the window's scale, so each caller says how large that is
/// (`aspen_client_core::media::fit`).
#[derive(Clone, Copy, Debug)]
pub enum Fit {
    /// Whole, within a box, at its own proportions (`ObjectFit::Contain`).
    Contain(Size<AbsoluteLength>),
    /// Filling a box, its overflow cut off (`ObjectFit::Cover`).
    Cover(Size<AbsoluteLength>),
    /// At its own size, as `ObjectFit::None` draws it.
    Whole,
}

impl Fit {
    pub fn contain(width: impl Into<AbsoluteLength>, height: impl Into<AbsoluteLength>) -> Fit {
        Fit::Contain(size(width.into(), height.into()))
    }

    pub fn cover(width: impl Into<AbsoluteLength>, height: impl Into<AbsoluteLength>) -> Fit {
        Fit::Cover(size(width.into(), height.into()))
    }

    /// A square of `side` filled, as an avatar or a thumbnail is.
    pub fn square(side: impl Into<AbsoluteLength>) -> Fit {
        let side = side.into();
        Fit::Cover(size(side, side))
    }

    fn want(self, drawing: Drawing) -> Want {
        let device =
            |length: AbsoluteLength| f32::from(length.to_pixels(drawing.rem)) * drawing.scale;
        match self {
            Fit::Contain(room) => Want::contain(device(room.width), device(room.height)),
            Fit::Cover(room) => Want::cover(device(room.width), device(room.height)),
            Fit::Whole => Want::whole(),
        }
    }
}

/// The picture at `src` filling the box it is laid out in, `object_fit` as GPUI's, read for the
/// box's size once layout has said it: for a picture whose box its caller cannot know, such as an
/// emoji in a line of text, which is as large as the text's size makes it. `stand_in` is drawn
/// in the box until the picture is here, and where it cannot be read.
pub fn filling(
    src: String,
    object_fit: ObjectFit,
    stand_in: impl Fn() -> AnyElement + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let (width, height) = (bounds.size.width, bounds.size.height);
            let fit = match object_fit {
                // Stretched, each side is as large as the box's.
                ObjectFit::Cover | ObjectFit::Fill => Fit::cover(width, height),
                ObjectFit::Contain | ObjectFit::ScaleDown => Fit::contain(width, height),
                ObjectFit::None => Fit::Whole,
            };
            let mut drawn = match Media::global(cx).picture(&src, fit, cx) {
                Seen::Ready(image) => img(image)
                    .size_full()
                    .object_fit(object_fit)
                    .into_any_element(),
                Seen::Reading | Seen::Failed => stand_in(),
            };
            drawn.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            drawn
        },
        |_, mut drawn, window, cx| drawn.paint(window, cx),
    )
    .size_full()
}

/// What a window draws at, which turns a [`Fit`]'s logical lengths into the device's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drawing {
    scale: f32,
    rem: Pixels,
}

/// A picture kept, or why it is not: `failures` counts the reads of it that failed in a row.
enum Slot {
    /// Being read for the first time, for everything asked of it meanwhile.
    Reading(Want),
    Ready(Decoded, Larger),
    /// Its last read failed, and it waits to be read again.
    Failed {
        failures: u32,
    },
    /// Its last read failed, and it is read again when next drawn.
    Due {
        failures: u32,
    },
}

/// A larger decoding of a picture already kept, asked for once something draws it larger than it
/// was decoded. The kept one is drawn meanwhile, and stays when the larger cannot be read.
enum Larger {
    None,
    /// Being read again, for everything asked of it meanwhile.
    Reading(Want),
    /// Its last read failed, and it waits to be read again; `failures` counts the reads of it
    /// that failed in a row.
    Failed {
        failures: u32,
    },
    /// Its last read failed, and it is read again when next drawn larger.
    Due {
        failures: u32,
    },
}

struct Decoded {
    image: Arc<RenderImage>,
    blurred: Arc<RenderImage>,
    /// What its frames take, decoded, the blurred one's included.
    bytes: usize,
    /// The picture's own size, turned as its orientation says, before it was fitted.
    source: (u32, u32),
    /// What it was decoded for.
    want: Want,
}

impl Decoded {
    fn size(&self) -> (u32, u32) {
        let size = self.image.size(0);
        (size.width.0.max(0) as u32, size.height.0.max(0) as u32)
    }

    fn serves(&self, want: Want) -> bool {
        want.covered_by(self.size(), self.source, MAX_SIDE)
    }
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
    /// What the window draws at, noted by [`Media::note_window`] each time it draws. The app
    /// draws in one window; were there several, a picture asked for by each would be decoded for
    /// the largest, since what is asked is merged.
    drawing: Cell<Drawing>,
}

impl Global for Media {}

impl Media {
    /// Makes the app's `Media` when there is none yet.
    pub fn install(io: &Io, cx: &mut App) {
        if cx.has_global::<Media>() {
            return;
        }
        Media::install_reading(io, Rc::new(io.clone()), cx);
    }

    fn install_reading(io: &Io, reader: Rc<dyn MediaReader>, cx: &mut App) {
        let media = Media {
            heads: Rc::new(Heads::new(reader.clone())),
            reader,
            runtime: Rc::new(io.clone()),
            io: io.clone(),
            pictures: Rc::default(),
            asked_heads: Rc::default(),
            locals: Rc::default(),
            next_local: Cell::new(0),
            arrivals: cx.new(|_| Arrivals),
            drawing: Cell::new(Drawing {
                scale: 1.,
                rem: px(16.),
            }),
        };
        cx.set_global(media);
    }

    pub fn global(cx: &App) -> &Media {
        cx.global::<Media>()
    }

    pub fn io(&self) -> &Io {
        &self.io
    }

    /// Notes the scale and rem size `window` draws at, which every picture asked for until the
    /// next note is decoded for. Called as the window draws, before anything in it asks.
    pub fn note_window(window: &Window, cx: &App) {
        if let Some(media) = cx.try_global::<Media>() {
            media.drawing.set(Drawing {
                scale: window.scale_factor(),
                rem: window.rem_size(),
            });
        }
    }

    /// What files are read from storage through.
    #[cfg(not(target_family = "wasm"))]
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
            Slot::Reading(_) => Seen::Reading,
            Slot::Ready(decoded, _) => Seen::Ready(decoded.image.clone()),
            Slot::Failed { .. } | Slot::Due { .. } => Seen::Failed,
        })
    }

    /// The picture's own size, turned as its orientation says, once it has been decoded: what it
    /// is drawn at where nothing said its size before it loaded. What was decoded of it may be
    /// smaller, fitted to where it is drawn.
    pub fn source_size(&self, url: &str) -> Option<(u32, u32)> {
        match self.pictures.borrow().get(url)? {
            Slot::Ready(decoded, _) => Some(decoded.source),
            Slot::Reading(_) | Slot::Failed { .. } | Slot::Due { .. } => None,
        }
    }

    #[cfg(feature = "automation")]
    pub(crate) fn kept(&self) -> crate::automation::PicturesKept {
        let mut kept = crate::automation::PicturesKept {
            ready: 0,
            reading: 0,
            bytes: 0,
        };
        for slot in self.pictures.borrow().values() {
            match slot {
                Slot::Ready(decoded, larger) => {
                    kept.ready += 1;
                    kept.bytes += decoded.bytes;
                    match larger {
                        Larger::Reading(_) => kept.reading += 1,
                        Larger::None | Larger::Failed { .. } | Larger::Due { .. } => {}
                    }
                }
                Slot::Reading(_) => kept.reading += 1,
                Slot::Failed { .. } | Slot::Due { .. } => {}
            }
        }
        kept
    }

    /// The picture at `url`, drawn as `fit` says, read now unless it is kept or on its way. One
    /// kept smaller than `fit` needs is drawn while it is read again larger.
    pub fn picture(&self, url: &str, fit: Fit, cx: &App) -> Seen {
        self.seen(url, fit, cx, |decoded| decoded.image.clone())
    }

    /// A blurred stand-in for the picture at `url`, drawn where the picture is a spoiler not yet
    /// revealed: the picture's colours with nothing of it legible. `fit` is how the picture
    /// itself is drawn once revealed, so the reveal draws a decoding already made.
    pub fn blurred(&self, url: &str, fit: Fit, cx: &App) -> Seen {
        self.seen(url, fit, cx, |decoded| decoded.blurred.clone())
    }

    fn seen(
        &self,
        url: &str,
        fit: Fit,
        cx: &App,
        of: impl Fn(&Decoded) -> Arc<RenderImage>,
    ) -> Seen {
        let want = fit.want(self.drawing.get());
        let mut pictures = self.pictures.borrow_mut();
        // The reads of it that failed in a row, when it is to be read now.
        let (seen, read) = match pictures.get_index_of(url) {
            None => {
                pictures.insert(url.to_owned(), Slot::Reading(want));
                (Seen::Reading, Some(0))
            }
            Some(at) => {
                let last = pictures.len() - 1;
                pictures.move_index(at, last);
                let slot = &mut pictures[last];
                match slot {
                    Slot::Reading(asked) => {
                        *asked = asked.merge(want);
                        (Seen::Reading, None)
                    }
                    Slot::Ready(decoded, larger) => {
                        let read = match larger {
                            Larger::None if !decoded.serves(want) => Some(0),
                            Larger::Due { failures } if !decoded.serves(want) => Some(*failures),
                            Larger::Reading(asked) => {
                                *asked = asked.merge(want);
                                None
                            }
                            Larger::None | Larger::Due { .. } | Larger::Failed { .. } => None,
                        };
                        if read.is_some() {
                            *larger = Larger::Reading(decoded.want.merge(want));
                        }
                        (Seen::Ready(of(decoded)), read)
                    }
                    Slot::Failed { .. } => (Seen::Failed, None),
                    Slot::Due { failures } => {
                        let failures = *failures;
                        *slot = Slot::Reading(want);
                        (Seen::Reading, Some(failures))
                    }
                }
            }
        };
        drop(pictures);
        if let Some(failures) = read {
            self.read(url.to_owned(), failures, cx);
        }
        seen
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
        if let Some(Slot::Ready(decoded, _)) = released {
            cx.drop_image(decoded.image, None);
            cx.drop_image(decoded.blurred, None);
        }
    }

    /// Whether `url` names a picture on this device, which has no address anywhere else.
    pub fn is_local(url: &str) -> bool {
        url.starts_with(LOCAL_SCHEME)
    }

    /// Reads the picture at `url`, whose reads have failed `failures` times in a row, and decodes
    /// it for what its slot asks once its bytes are here,
    /// which may be more than was asked when the read began. Nothing of the bytes is kept: a
    /// picture drawn larger later is read again, which costs a read only when the window, the
    /// pane, or the zoom grows, against holding every picture's file for as long as it is kept.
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
            let bytes = match local {
                Some(body) => {
                    background
                        .spawn(async move { read_local(&body).map(Bytes::Local) })
                        .await
                }
                None => match reader
                    .read_media(url.clone(), MAX_PICTURE_BYTES, Box::new(|_| false))
                    .await
                {
                    Ok(read) if read.is_success() && read.complete => Some(Bytes::Read(read.body)),
                    Ok(read) => {
                        log::debug!(
                            "a picture was not read: status {}, whole {}",
                            read.status,
                            read.complete
                        );
                        None
                    }
                    Err(_) => None,
                },
            };
            // Bound first: a borrow in the `match` below would be held across the decode's await,
            // while the UI thread asks for pictures.
            let want = asked(&pictures.borrow(), &url);
            let decoded = match (bytes, want) {
                (_, None) => return,
                (None, Some(_)) => None,
                (Some(bytes), Some(want)) => {
                    background
                        .spawn(async move { decode(bytes.as_ref(), want) })
                        .await
                }
            };
            let settled = cx.update(|cx| settle(&pictures, &arrivals, &url, decoded, failures, cx));
            // A file on this device that is no picture stays failed: unlike storage's answer,
            // it will not be different the next time.
            if Media::is_local(&url) {
                return;
            }
            match settled {
                Settled::Failed => {
                    background.timer(wait).await;
                    let mut pictures = pictures.borrow_mut();
                    if let Some(slot) = pictures.get_mut(&url)
                        && let Slot::Failed { failures } = *slot
                    {
                        *slot = Slot::Due { failures };
                    }
                }
                Settled::LargerFailed => {
                    background.timer(wait).await;
                    if let Some(Slot::Ready(_, larger)) = pictures.borrow_mut().get_mut(&url)
                        && let Larger::Failed { failures } = *larger
                    {
                        *larger = Larger::Due { failures };
                    }
                }
                Settled::Kept | Settled::Unasked => {}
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

/// What its slot asks of a read of the picture at `url` that has its bytes: `None` when nothing
/// waits for it, the picture having been let go meanwhile.
fn asked(pictures: &IndexMap<String, Slot>, url: &str) -> Option<Want> {
    match pictures.get(url)? {
        Slot::Reading(want) | Slot::Ready(_, Larger::Reading(want)) => Some(*want),
        Slot::Ready(_, Larger::None | Larger::Failed { .. } | Larger::Due { .. })
        | Slot::Failed { .. }
        | Slot::Due { .. } => None,
    }
}

/// What became of a read once it settled.
enum Settled {
    Kept,
    Failed,
    /// A larger decoding could not be made; the smaller is kept.
    LargerFailed,
    /// Nothing waited for it.
    Unasked,
}

/// Keeps what was decoded of the picture at `url`, or that it failed once more after `failures`,
/// in place of what was kept of it, and tells whoever drew it meanwhile; nothing when nothing waits for it, since what it
/// was read for has gone too.
fn settle(
    pictures: &RefCell<IndexMap<String, Slot>>,
    arrivals: &Entity<Arrivals>,
    url: &str,
    decoded: Option<Decoded>,
    failures: u32,
    cx: &mut App,
) -> Settled {
    let (settled, let_go) = {
        let mut pictures = pictures.borrow_mut();
        let Some(slot) = pictures.get_mut(url) else {
            return Settled::Unasked;
        };
        let (settled, replaced) = match (slot, decoded) {
            (slot @ Slot::Reading(_), Some(decoded)) => {
                *slot = Slot::Ready(decoded, Larger::None);
                (Settled::Kept, None)
            }
            (slot @ Slot::Reading(_), None) => {
                *slot = Slot::Failed {
                    failures: failures + 1,
                };
                (Settled::Failed, None)
            }
            (slot @ Slot::Ready(_, Larger::Reading(_)), Some(decoded)) => {
                match std::mem::replace(slot, Slot::Ready(decoded, Larger::None)) {
                    Slot::Ready(smaller, _) => (Settled::Kept, Some(smaller)),
                    Slot::Reading(_) | Slot::Failed { .. } | Slot::Due { .. } => {
                        (Settled::Kept, None)
                    }
                }
            }
            (Slot::Ready(_, larger @ Larger::Reading(_)), None) => {
                *larger = Larger::Failed {
                    failures: failures + 1,
                };
                (Settled::LargerFailed, None)
            }
            (
                Slot::Ready(_, Larger::None | Larger::Failed { .. } | Larger::Due { .. })
                | Slot::Failed { .. }
                | Slot::Due { .. },
                _,
            ) => {
                return Settled::Unasked;
            }
        };
        let mut let_go = keep_within(&mut pictures);
        let_go.extend(replaced);
        (settled, let_go)
    };
    for decoded in let_go {
        cx.drop_image(decoded.image, None);
        cx.drop_image(decoded.blurred, None);
    }
    match settled {
        Settled::Kept | Settled::Failed => {
            arrivals.update(cx, |_, cx| cx.emit(Arrived(url.to_owned())));
        }
        Settled::LargerFailed | Settled::Unasked => {}
    }
    settled
}

/// Lets go of the least recently drawn pictures until what is kept is within [`KEPT_BYTES`] and
/// [`KEPT_PICTURES`], never one still being read for the first time, and gives back what was let
/// go so its images can leave the GPU's atlas too.
fn keep_within(pictures: &mut IndexMap<String, Slot>) -> Vec<Decoded> {
    let mut held: usize = pictures
        .values()
        .map(|slot| match slot {
            Slot::Ready(decoded, _) => decoded.bytes,
            Slot::Reading(_) | Slot::Failed { .. } | Slot::Due { .. } => 0,
        })
        .sum();
    let mut evicted = Vec::new();
    let mut at = 0;
    // The newest is the one just kept, never let go for its own sake.
    while at + 1 < pictures.len() && (held > KEPT_BYTES || pictures.len() > KEPT_PICTURES) {
        match pictures[at] {
            Slot::Reading(_) => at += 1,
            Slot::Ready(..) | Slot::Failed { .. } | Slot::Due { .. } => {
                if let Some((_, Slot::Ready(decoded, _))) = pictures.shift_remove_index(at) {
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

/// A picture's file, read from storage or from this device.
enum Bytes {
    Read(Vec<u8>),
    Local(Arc<[u8]>),
}

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        match self {
            Bytes::Read(bytes) => bytes,
            Bytes::Local(bytes) => bytes,
        }
    }
}

/// Decodes a picture's file, whatever its media type claims, by what its bytes are, within
/// limits: its EXIF orientation applied, an animation's frames each kept with its delay, scaled
/// down to the size `want` asks of it (`Want::size`, within [`MAX_SIDE`]), and swapped to the
/// BGRA order GPUI draws. `None` for anything that is not a picture this build decodes, or past a
/// limit.
fn decode(bytes: &[u8], want: Want) -> Option<Decoded> {
    let format = image::guess_format(bytes).ok()?;
    let (frames, source) = match format {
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
            let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
            reader.limits(limits());
            still(reader.into_decoder().ok()?, want)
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
        source,
        want,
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

/// A still picture's one frame, fitted, and the picture's own size.
fn still(decoder: impl ImageDecoder, want: Want) -> Option<(Vec<Frame>, (u32, u32))> {
    let mut decoder = decoder;
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    let image = image.into_rgba8();
    let source = image.dimensions();
    let (width, height) = want.size(source, MAX_SIDE);
    Some((
        vec![bgra(Frame::new(resized(image, width, height)))],
        source,
    ))
}

/// An animation's frames, fitted, or its first alone where all of them would take more than
/// [`MAX_ANIMATION_BYTES`], and the size of its first. A frame that fails to decode is skipped,
/// as GPUI's own decoder does; none decoded is a failure.
fn animation<'a>(
    decoder: impl AnimationDecoder<'a>,
    want: Want,
) -> Option<(Vec<Frame>, (u32, u32))> {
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
    Some((frames, source?)).filter(|(frames, _)| !frames.is_empty())
}

/// `image` scaled to `width` × `height`, or as it is when it is that size already.
fn resized(image: RgbaImage, width: u32, height: u32) -> RgbaImage {
    if image.dimensions() == (width, height) {
        return image;
    }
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
    use super::{BLURRED_SIDE, Fit, MAX_SIDE, Media, Seen, decode};
    use aspen_client_core::media::fit::Want;
    use aspen_client_core::net::{Enough, MediaRead, MediaReader, Unanswered};
    use aspen_client_io::Io;
    use futures::future::LocalBoxFuture;
    use gpui_kit::{TestAppContext, px};
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;
    use std::rc::Rc;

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
        let decoded = decode(&png(3, 2), Want::whole()).expect("a PNG decodes");
        let frame = decoded.image.as_bytes(0).expect("one frame");
        // Red, stored blue first.
        assert_eq!(&frame[..4], &[0, 0, 255, 255]);
        let size = decoded.image.size(0);
        assert_eq!((size.width.0, size.height.0), (3, 2));
        assert!(decoded.bytes >= 3 * 2 * 4);
    }

    #[test]
    fn a_picture_past_the_largest_side_is_scaled_down_to_it() {
        let decoded = decode(&png(MAX_SIDE * 2, 10), Want::whole()).expect("a wide PNG decodes");
        let size = decoded.image.size(0);
        assert_eq!(size.width.0, MAX_SIDE as i32);
        assert_eq!(size.height.0, 5);
        let blurred = decoded.blurred.size(0);
        assert_eq!(blurred.width.0, BLURRED_SIDE as i32);
    }

    #[test]
    fn what_is_no_picture_is_not_decoded() {
        assert!(decode(b"not a picture at all", Want::whole()).is_none());
        assert!(decode(&[], Want::whole()).is_none());
        // A PNG cut short.
        let whole = png(4, 4);
        assert!(decode(&whole[..whole.len() / 2], Want::whole()).is_none());
    }

    #[test]
    fn a_picture_past_the_decoding_limits_is_refused() {
        // Four times the largest side kept is decoded, and scaled down; past it nothing is.
        let widest = decode(&png(MAX_SIDE * 4, 1), Want::whole()).expect("the widest decoded");
        assert_eq!(widest.image.size(0).width.0, MAX_SIDE as i32);
        assert!(decode(&png(MAX_SIDE * 4 + 1, 1), Want::whole()).is_none());
    }

    #[test]
    fn a_picture_is_decoded_as_large_as_it_is_drawn() {
        // A 1707×960 preview drawn within a message's 904×320.
        let decoded = decode(&png(1707, 960), Want::contain(904., 320.)).expect("decoded");
        assert_eq!(decoded.size(), (569, 320));
        assert_eq!(decoded.source, (1707, 960));
        assert!(
            decoded.bytes < 569 * 321 * 4 + 4096,
            "the fitted size is what is counted"
        );
        assert!(decoded.serves(Want::contain(904., 320.)));
        // Drawn larger (a display at twice the scale), it no longer serves.
        assert!(!decoded.serves(Want::contain(1808., 640.)));
        assert!(!decoded.serves(Want::whole()));
    }

    #[test]
    fn a_picture_smaller_than_its_box_is_decoded_as_it_is() {
        let decoded = decode(&png(40, 30), Want::contain(904., 320.)).expect("decoded");
        assert_eq!(decoded.size(), (40, 30));
        // Its own size serves any box, as nothing is decoded past it.
        assert!(decoded.serves(Want::whole()));
        assert!(decoded.serves(Want::cover(4000., 4000.)));
    }

    #[test]
    fn an_animation_is_fitted_frame_by_frame() {
        use image::codecs::gif::{GifEncoder, Repeat};
        use image::{Delay, Frame};
        let mut bytes = Vec::new();
        {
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
        }
        let decoded = decode(&bytes, Want::contain(100., 100.)).expect("a GIF decodes");
        assert_eq!(decoded.image.frame_count(), 2);
        assert_eq!(decoded.source, (400, 200));
        // 100 is rounded up to a step of 32: 128 across.
        assert_eq!(decoded.size(), (128, 64));
        let second = decoded.image.size(1);
        assert_eq!((second.width.0, second.height.0), (128, 64));
    }

    /// Answers every address with the same file, at once.
    struct Answering(Vec<u8>);

    impl MediaReader for Answering {
        fn read_media(
            &self,
            _: String,
            _: usize,
            _: Enough,
        ) -> LocalBoxFuture<'static, Result<MediaRead, Unanswered>> {
            let read = MediaRead {
                status: 200,
                content_type: None,
                body: self.0.clone(),
                complete: true,
            };
            Box::pin(async move { Ok(read) })
        }
    }

    fn drawn_width(seen: Seen) -> i32 {
        match seen {
            Seen::Ready(image) => image.size(0).width.0,
            Seen::Reading | Seen::Failed => panic!("the picture is not ready"),
        }
    }

    #[gpui_kit::test]
    fn a_picture_is_asked_for_while_it_is_read_and_read_again_larger(cx: &mut TestAppContext) {
        let io = Io::new().expect("the I/O runtime starts");
        cx.update(|cx| Media::install_reading(&io, Rc::new(Answering(png(1707, 960))), cx));
        let url = "https://storage.example/picture.png";
        let ask = |fit: Fit, cx: &mut TestAppContext| {
            cx.update(|cx| Media::global(cx).picture(url, fit, cx))
        };
        // Asked again between every step of the read and its decoding, as each frame drawn asks.
        let settle = |fit: Fit, cx: &mut TestAppContext| {
            while cx.executor().tick() {
                ask(fit, cx);
            }
            cx.run_until_parked();
        };
        let message = Fit::contain(px(904.), px(320.));
        assert!(matches!(ask(message, cx), Seen::Reading));
        settle(message, cx);
        assert_eq!(drawn_width(ask(message, cx)), 569);

        // Drawn larger, the kept one is drawn while it is read again, then replaced.
        let gallery = Fit::contain(px(1808.), px(640.));
        assert_eq!(drawn_width(ask(gallery, cx)), 569);
        settle(gallery, cx);
        assert_eq!(drawn_width(ask(gallery, cx)), 1138);
        // And it serves the smaller box too, so drawing there again reads nothing.
        assert_eq!(drawn_width(ask(message, cx)), 1138);
        assert!(!cx.executor().tick());
    }
}
