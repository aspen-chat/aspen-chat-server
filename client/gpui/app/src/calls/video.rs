//! The pictures of a call's videos as GPUI draws them. WebRTC hands each frame of a watched track
//! over on its own thread, already upright, BGRA, and scaled down to the bound its place on the
//! screen needs ([`Bound`]); the latest of each waits here, a wake is sent once however many
//! arrive before the window takes them, and the window makes each into an image, letting the one
//! it replaces go from the sprite atlas so a call holds one picture per video there, not one per
//! frame.

use aspen_client_webrtc::{VideoFrame, VideoWatch, WebRtc};
use futures::channel::mpsc;
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use voice_client::peer_connection::TrackId;

/// The most of a picture its place draws, in device pixels: a frame is scaled down to fit
/// within it before it leaves WebRTC, so a small place does not pay for a large frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    /// A camera, in its tile or full screen. A camera's picture is never shown wider than the
    /// call screen's four columns, nor taller than most of the window, so this is room enough
    /// for it on a dense display; a camera asked for gives 1920×1080 at most.
    Camera,
    /// A shared screen shown large or full screen: its own size, so its text is as sharp as
    /// the screen it was shared from.
    Whole,
    /// A shared screen's thumbnail, twice its logical size for a dense display.
    Thumbnail,
}

impl Bound {
    fn pixels(self) -> Option<(u32, u32)> {
        match self {
            Bound::Camera => Some((1280, 720)),
            Bound::Whole => None,
            Bound::Thumbnail => Some((320, 180)),
        }
    }
}

/// A video to watch: its track, whether it is mirrored (the user's own camera), and its bound.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub track: TrackId,
    pub mirror: bool,
    pub bound: Bound,
}

/// A frame not yet drawn.
struct Latest {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

struct Video {
    /// The bound it is watched within; watched again when its place needs another.
    bound: Bound,
    _watch: VideoWatch,
    latest: Arc<Mutex<Option<Latest>>>,
    image: Option<Arc<RenderImage>>,
}

pub struct Videos {
    videos: HashMap<TrackId, Video>,
    /// Whether a wake has been sent that the window has not taken yet.
    waiting: Arc<AtomicBool>,
    wake: mpsc::UnboundedSender<()>,
}

impl Videos {
    /// What holds the pictures, and the wakes to take them on, each sent once whatever number
    /// of frames arrive before `take_frames`.
    pub fn new() -> (Videos, mpsc::UnboundedReceiver<()>) {
        let (wake, woken) = mpsc::unbounded();
        (
            Videos {
                videos: HashMap::new(),
                waiting: Arc::new(AtomicBool::new(false)),
                wake,
            },
            woken,
        )
    }

    /// Watches the tracks of `wanted`, each as it says, and lets go of every other. A track
    /// whose bound changed is watched anew, keeping its picture until the next frame.
    pub fn follow(&mut self, webrtc: &WebRtc, wanted: &[Wanted], cx: &mut App) {
        let gone: Vec<TrackId> = self
            .videos
            .keys()
            .filter(|track| !wanted.iter().any(|wanted| wanted.track == **track))
            .cloned()
            .collect();
        for track in gone {
            if let Some(image) = self.videos.remove(&track).and_then(|video| video.image) {
                cx.drop_image(image, None);
            }
        }
        for Wanted {
            track,
            mirror,
            bound,
        } in wanted
        {
            let kept = match self.videos.get(track) {
                Some(video) if video.bound == *bound => continue,
                Some(_) => self.videos.remove(track).and_then(|video| video.image),
                None => None,
            };
            let latest = Arc::new(Mutex::new(None));
            let sink = {
                let latest = latest.clone();
                let waiting = self.waiting.clone();
                let wake = self.wake.clone();
                Box::new(move |frame: VideoFrame<'_>| {
                    {
                        let mut held = latest.lock().expect("frame lock");
                        // The buffer of a frame not yet drawn is reused for its successor.
                        let mut bgra = held.take().map_or_else(Vec::new, |held: Latest| held.bgra);
                        bgra.clear();
                        bgra.extend_from_slice(frame.bgra);
                        *held = Some(Latest {
                            width: frame.width,
                            height: frame.height,
                            bgra,
                        });
                    }
                    if !waiting.swap(true, Ordering::AcqRel) {
                        let _ = wake.unbounded_send(());
                    }
                })
            };
            match webrtc.watch(track, *mirror, bound.pixels(), sink) {
                Some(watch) => {
                    self.videos.insert(
                        track.clone(),
                        Video {
                            bound: *bound,
                            _watch: watch,
                            latest,
                            image: kept,
                        },
                    );
                }
                None => {
                    if let Some(image) = kept {
                        cx.drop_image(image, None);
                    }
                }
            }
        }
    }

    /// Makes an image of each video's newest frame; whether any was new.
    pub fn take_frames(&mut self, cx: &mut App) -> bool {
        self.waiting.store(false, Ordering::Release);
        let mut any = false;
        for video in self.videos.values_mut() {
            let Some(latest) = video.latest.lock().expect("frame lock").take() else {
                continue;
            };
            let Some(buffer) = image::RgbaImage::from_raw(latest.width, latest.height, latest.bgra)
            else {
                continue;
            };
            let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
            if let Some(old) = video.image.replace(image) {
                cx.drop_image(old, None);
            }
            any = true;
        }
        any
    }

    /// The newest picture of `track`, once one has arrived.
    pub fn image(&self, track: &TrackId) -> Option<Arc<RenderImage>> {
        self.videos.get(track)?.image.clone()
    }

    /// Lets go of every watch and picture.
    pub fn clear(&mut self, cx: &mut App) {
        for video in std::mem::take(&mut self.videos).into_values() {
            if let Some(image) = video.image {
                cx.drop_image(image, None);
            }
        }
    }
}
