//! A desktop's player: `aspen_client_media`'s, which reads the file from storage, decodes it with
//! what this build has, and plays it to the speaker the app's sounds take (`sounds`). The window
//! makes each picture an image as it is due.

use super::{Opening, Players, State, Status, Wake};
use crate::media::Media;
use aspen_client_media::frame;
use aspen_client_media::player::{self, Options, PlayFailure, Player};
use aspen_client_media::video::{Chain, VideoDecoders};
use gpui_kit::*;
use std::sync::Arc;
use std::time::Instant;

/// One sound or video being played.
pub struct File {
    player: Player,
    /// The picture last drawn of a video, and its image.
    picture: Option<(Arc<frame::Picture>, Arc<RenderImage>)>,
    /// The room its pictures are made for, in device pixels; nothing for a sound.
    room: (u32, u32),
    /// Where the file opens if this build turns out unable to decode it: a video, whose poster
    /// the reader pressed to play it.
    hand_off: Option<HandOff>,
}

/// A pressed video's address, opened in the system's browser if this build cannot decode it, and
/// the window it was pressed in.
struct HandOff {
    url: String,
    window: AnyWindowHandle,
}

/// A video's picture as one frame draws it.
pub struct Picture {
    image: Option<Arc<RenderImage>>,
    /// The image it takes the place of, to give back.
    replaced: Option<Arc<RenderImage>>,
    playing: bool,
}

impl File {
    pub fn open(opening: &Opening, gain: f32, wake: Wake, cx: &mut App) -> Result<File, String> {
        let room = opening.room.unwrap_or_default();
        let player = Player::open(Options {
            fetch: Arc::new(Media::global(cx).io().clone()),
            url: opening.url.clone(),
            content_type: Some(opening.mime_type.clone()),
            speaker: Some(crate::sounds::media_speaker(&opening.output, cx)),
            decoders: decoders(cx),
            notify: Arc::new(move || wake.wake()),
            room,
            gain,
        });
        Ok(File {
            player,
            picture: None,
            room,
            hand_off: opening.room.map(|_| HandOff {
                url: opening.url.clone(),
                window: opening.window,
            }),
        })
    }

    pub fn play(&self) {
        self.player.play();
    }

    pub fn pause(&self) {
        self.player.pause();
    }

    pub fn seek(&self, seconds: f64) {
        self.player.seek(seconds);
    }

    pub fn set_gain(&self, gain: f32) {
        self.player.set_gain(gain);
    }

    pub fn state(&self) -> State {
        let state = self.player.state();
        State {
            status: match state.status {
                player::Status::Opening | player::Status::Paused => Status::Paused,
                player::Status::Playing => Status::Playing,
                player::Status::Ended => Status::Ended,
                player::Status::Failed(_) => Status::Failed,
            },
            position: state.position,
            duration: state.duration,
        }
    }

    /// The picture to draw now in `room` (device pixels), made an image when it changes.
    pub fn picture(&mut self, room: (u32, u32)) -> Picture {
        if self.room != room {
            self.player.set_room(room.0, room.1);
            self.room = room;
        }
        let mut replaced = None;
        if let Some(picture) = self.player.picture(Instant::now())
            && self
                .picture
                .as_ref()
                .is_none_or(|(shown, _)| !Arc::ptr_eq(shown, &picture))
            && let Some(buffer) =
                image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra.clone())
        {
            let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
            replaced = self
                .picture
                .replace((picture, image))
                .map(|(_, image)| image);
        }
        Picture {
            image: self.picture.as_ref().map(|(_, image)| image.clone()),
            replaced,
            playing: matches!(self.state().status, Status::Playing),
        }
    }

    /// Lets go of the player, giving its picture back.
    pub fn close(self, cx: &mut App) {
        if let Some((_, image)) = self.picture {
            cx.drop_image(image, None);
        }
    }
}

impl Picture {
    /// The picture fitted to the whole of its parent; `None` before there is one. While the video
    /// plays, the window is drawn again for the next.
    pub fn draw(self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        if let Some(replaced) = self.replaced {
            cx.drop_image(replaced, Some(window));
        }
        if self.playing {
            window.request_animation_frame();
        }
        self.image.map(|image| {
            // Placed in its parent's bounds, which a share of them alone would not hold it to: its
            // own shape decides the height where its parent's is not known as it is laid out.
            img(image)
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        })
    }
}

/// Whether the reader can set how loud a player is.
pub fn sets_volume() -> bool {
    true
}

impl Players {
    /// Opens in the system's browser each pressed video this build cannot decode (H.264 where
    /// it has no decoder of it), as the press asked for it to play. An H.264 video that opens there
    /// for want of a library the reader can download says where Settings offers it, in the
    /// window it was pressed in.
    pub(super) fn hand_off(cx: &mut App) {
        let handed: Vec<(HandOff, bool)> = cx
            .global_mut::<Players>()
            .slots
            .values_mut()
            .filter_map(|slot| {
                let h264 = match slot.file.player.state().status {
                    player::Status::Failed(PlayFailure::NoDecoder { codec, .. }) => {
                        codec == aspen_client_media::video::codecs::CODEC_ID_H264
                    }
                    player::Status::Failed(PlayFailure::Unplayable(_)) => false,
                    player::Status::Failed(PlayFailure::Read(_))
                    | player::Status::Opening
                    | player::Status::Playing
                    | player::Status::Paused
                    | player::Status::Ended => return None,
                };
                Some((slot.file.hand_off.take()?, h264))
            })
            .collect();
        for (HandOff { url, window }, h264) in handed {
            cx.open_url(&url);
            #[cfg(target_os = "linux")]
            if h264 && crate::h264::missing(cx) {
                let _ = window.update(cx, |_, window, cx| crate::h264::handed_off(window, cx));
            }
            #[cfg(not(target_os = "linux"))]
            let _ = (window, h264);
        }
    }
}

/// The video decoders this build has: the WebRTC library's VP8, VP9, and AV1 where it links it,
/// on Linux OpenH264's H.264 where a library is there (`h264`), and on macOS VideoToolbox's
/// H.264 and HEVC.
fn decoders(cx: &App) -> Arc<dyn VideoDecoders> {
    let mut decoders: Vec<Arc<dyn VideoDecoders>> =
        vec![Arc::new(aspen_client_webrtc::LibraryDecoders)];
    #[cfg(target_os = "linux")]
    decoders.extend(crate::h264::decoders(cx));
    #[cfg(not(target_os = "linux"))]
    let _ = cx;
    #[cfg(target_os = "macos")]
    decoders.push(Arc::new(aspen_client_media::videotoolbox::VideoToolbox));
    Arc::new(Chain(decoders))
}
