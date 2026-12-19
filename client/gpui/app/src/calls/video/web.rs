//! A page's videos: the browser decodes and plays each, in step with its sound, and the renderer
//! copies its newest frame into a texture as it presents (`gpui::LiveImage`), so a frame passes
//! through none of this; only a picture's first frame, or one of another size, has the call
//! screen drawn again.

use super::Wanted;
use aspen_client_webrtc::{VideoWatch, WebRtc};
use futures::channel::mpsc;
use gpui_kit::*;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use voice_client::peer_connection::TrackId;

/// What a video shows, kept up to date as it is drawn.
#[derive(Clone)]
pub struct Picture(LiveImage);

impl Picture {
    pub fn size(&self) -> Size<DevicePixels> {
        self.0.size()
    }

    /// The picture fitted to the whole of its parent as `fit` says, its corners rounded by
    /// `radius` where it reaches the parent's.
    pub fn filling(self, fit: ObjectFit, radius: Pixels) -> AnyElement {
        surface(self.0)
            .object_fit(fit)
            .size_full()
            .rounded(radius)
            .into_any_element()
    }
}

struct Video {
    _watch: VideoWatch,
    picture: LiveImage,
}

pub struct Videos {
    videos: HashMap<TrackId, Video>,
    wake: mpsc::UnboundedSender<()>,
}

impl Videos {
    /// What holds the pictures, and the wakes to draw the call screen again on.
    pub fn new() -> (Videos, mpsc::UnboundedReceiver<()>) {
        let (wake, woken) = mpsc::unbounded();
        (
            Videos {
                videos: HashMap::new(),
                wake,
            },
            woken,
        )
    }

    /// Watches the tracks of `wanted`, and lets go of every other.
    pub fn follow(&mut self, webrtc: &WebRtc, wanted: &[Wanted], _: &mut App) {
        self.videos
            .retain(|track, _| wanted.iter().any(|wanted| wanted.track == *track));
        for Wanted {
            track,
            mirror,
            bound: _,
        } in wanted
        {
            if self.videos.contains_key(track) {
                continue;
            }
            let shown: Rc<OnceCell<LiveImage>> = Rc::default();
            let watch = webrtc.watch(track, {
                let (shown, wake) = (shown.clone(), self.wake.clone());
                move |width, height| {
                    if let Some(picture) = shown.get()
                        && picture.frame_arrived(width, height)
                    {
                        let _ = wake.unbounded_send(());
                    }
                }
            });
            if let Some(watch) = watch {
                let picture = LiveImage::new(watch.video().clone(), *mirror);
                let picture = shown.get_or_init(|| picture).clone();
                self.videos.insert(
                    track.clone(),
                    Video {
                        _watch: watch,
                        picture,
                    },
                );
            }
        }
    }

    /// Whether a picture's shape has changed since it was drawn, which is what a wake says.
    pub fn take_frames(&mut self, _: &mut App) -> bool {
        true
    }

    /// The picture of `track`, once a frame of it has arrived.
    pub fn picture(&self, track: &TrackId) -> Option<Picture> {
        let picture = &self.videos.get(track)?.picture;
        (picture.size() != Size::default()).then(|| Picture(picture.clone()))
    }
}
