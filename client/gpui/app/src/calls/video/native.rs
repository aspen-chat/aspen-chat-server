//! A desktop's videos. WebRTC hands each frame of a watched track over on its own thread, already
//! upright, BGRA, and scaled down to the bound its place on the screen needs ([`Bound`]); the
//! latest of each waits here, a wake is sent once however many arrive before the window takes
//! them, and the window makes each into an image, letting the one it replaces go from the sprite
//! atlas so a call holds one picture per video there, not one per frame.

use super::{Bound, Wanted};
use aspen_client_webrtc::{VideoFrame, VideoWatch, WebRtc};
use futures::channel::mpsc;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use voice_client::peer_connection::TrackId;

impl Bound {
    fn pixels(self) -> Option<(u32, u32)> {
        match self {
            Bound::Camera => Some((1280, 720)),
            Bound::Whole => None,
            Bound::Thumbnail => Some((320, 180)),
        }
    }
}

/// A video's newest frame.
#[derive(Clone)]
pub struct Picture(Arc<RenderImage>);

impl Picture {
    pub fn size(&self) -> Size<DevicePixels> {
        self.0.size(0)
    }

    /// The picture fitted to the whole of its parent as `fit` says, its corners rounded by
    /// `radius` where it covers its parent; GPUI would round those of one that does not wherever
    /// they fall.
    pub fn filling(self, fit: ObjectFit, radius: Pixels) -> AnyElement {
        let covers = matches!(fit, ObjectFit::Cover | ObjectFit::Fill);
        img(self.0)
            .size_full()
            .object_fit(fit)
            .when(covers, |picture| picture.rounded(radius))
            .into_any_element()
    }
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
    pub fn picture(&self, track: &TrackId) -> Option<Picture> {
        self.videos.get(track)?.image.clone().map(Picture)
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
