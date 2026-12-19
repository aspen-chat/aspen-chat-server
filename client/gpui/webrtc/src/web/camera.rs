//! The camera through `getUserMedia`, as `browserMedia.ts` opens it.

use super::microphone::named;
use super::{Listening, Page, WebRtc, media_devices, said};
use crate::CameraError;
use futures::channel::oneshot;
use std::cell::RefCell;
use voice_client::peer_connection::TrackId;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    ConstrainDomStringParameters, ConstrainDoubleRange, ConstrainLongRange, MediaDeviceInfo,
    MediaDeviceKind, MediaStream, MediaStreamConstraints, MediaStreamTrack, MediaStreamTrackState,
    MediaTrackConstraints,
};

/// What a camera is asked for, the most most give: 1080p at 30 frames a second.
const WIDTH: i32 = 1920;
const HEIGHT: i32 = 1080;
const FRAME_RATE: f64 = 30.;

/// A camera or a screen open now, sent as it is captured.
pub(super) struct Capture {
    track: MediaStreamTrack,
    /// The sound captured with a screen, which closes with it.
    sound: Option<TrackId>,
    _ended: Option<Listening>,
}

/// Which way a camera faces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Facing {
    Front,
    Back,
}

impl WebRtc {
    /// Opens the camera of this id, or the browser's own choice, else each other until one opens,
    /// since one that another program holds, or that was unplugged since it was chosen, is no
    /// reason to go without the rest. It asks the user where they have not allowed it.
    pub async fn open_camera(&self, id: Option<&str>) -> Result<TrackId, CameraError> {
        let cameras = cameras()
            .await
            .map_err(|error| CameraError::Failed(said(&error)))?;
        if cameras.is_empty() {
            return Err(CameraError::NoCamera);
        }
        let others = cameras
            .iter()
            .map(String::as_str)
            .filter(|camera| !camera.is_empty() && Some(*camera) != id)
            .map(Some);
        let mut failures = Vec::new();
        let mut only_missing = true;
        for id in std::iter::once(id).chain(others) {
            match capture(id).await {
                Ok(track) => return Ok(self.0.keep(track)),
                Err(error)
                    if named(&error, "NotAllowedError") || named(&error, "SecurityError") =>
                {
                    return Err(CameraError::Denied);
                }
                Err(error) => {
                    only_missing &= named(&error, "NotFoundError");
                    failures.push(said(&error));
                }
            }
        }
        Err(if only_missing {
            CameraError::NoCamera
        } else {
            CameraError::Failed(failures.join("; "))
        })
    }

    /// Whether the camera `track` faces whoever uses it, or does not say, so that their own
    /// picture is shown them as a mirror would: every camera but a phone's back one
    /// (`trackFacing`).
    pub fn faces_user(&self, track: &TrackId) -> bool {
        let Some(track) = self.0.track(track) else {
            return true;
        };
        match facing(&track) {
            Some(Facing::Back) => false,
            Some(Facing::Front) | None => true,
        }
    }

    /// Settles once `track`, a camera or a screen open now, has ended by itself: unplugged, taken
    /// by the system, or stopped by the browser's own control. Cancelled when it is closed.
    pub fn ended(&self, track: &TrackId) -> oneshot::Receiver<()> {
        let (tell, told) = oneshot::channel();
        if let Some(capture) = self.0.captures.borrow_mut().get_mut(track) {
            // It may have ended while the page was doing something else.
            if capture.track.ready_state() == MediaStreamTrackState::Ended {
                let _ = tell.send(());
                return told;
            }
            let tell = RefCell::new(Some(tell));
            capture._ended = Some(Listening::to(&capture.track, "ended", move |_| {
                if let Some(tell) = tell.take() {
                    let _ = tell.send(());
                }
            }));
        }
        told
    }
}

impl Page {
    /// Keeps `track`, just captured, until it is closed, and names it.
    pub(super) fn keep(&self, track: MediaStreamTrack) -> TrackId {
        let id = TrackId(track.id());
        let capture = Capture {
            track,
            sound: None,
            _ended: None,
        };
        self.captures.borrow_mut().insert(id.clone(), capture);
        id
    }

    /// Has the sound `sound` close with the screen `picture`, both kept.
    pub(super) fn keep_with(&self, picture: &TrackId, sound: TrackId) {
        if let Some(capture) = self.captures.borrow_mut().get_mut(picture) {
            capture.sound = Some(sound);
        }
    }

    /// Closes the camera or screen `track`, and the sound captured with it; whether it was one.
    pub(super) fn close_capture(&self, track: &TrackId) -> bool {
        let Some(capture) = self.captures.borrow_mut().remove(track) else {
            return false;
        };
        capture.track.stop();
        if let Some(sound) = capture.sound {
            self.close_capture(&sound);
        }
        true
    }

    /// The track of the camera, the screen, or the sound captured with it, of this name, open
    /// now.
    pub(super) fn captured(&self, track: &TrackId) -> Option<MediaStreamTrack> {
        Some(self.captures.borrow().get(track)?.track.clone())
    }
}

/// The ids of the cameras the browser lists, each empty until it names them.
async fn cameras() -> Result<Vec<String>, JsValue> {
    let Some(media) = media_devices() else {
        return Ok(Vec::new());
    };
    let listed = JsFuture::from(media.enumerate_devices()?).await?;
    Ok(js_sys::Array::from(&listed)
        .iter()
        .map(|device| device.unchecked_into::<MediaDeviceInfo>())
        .filter(|device| device.kind() == MediaDeviceKind::Videoinput)
        .map(|device| device.device_id())
        .collect())
}

async fn capture(id: Option<&str>) -> Result<MediaStreamTrack, JsValue> {
    let devices = media_devices().ok_or("this page is given no devices")?;
    let video = MediaTrackConstraints::new();
    let (width, height) = (ConstrainLongRange::new(), ConstrainLongRange::new());
    width.set_ideal(WIDTH);
    height.set_ideal(HEIGHT);
    video.set_width_constrain_long_range(&width);
    video.set_height_constrain_long_range(&height);
    let frame_rate = ConstrainDoubleRange::new();
    frame_rate.set_ideal(FRAME_RATE);
    video.set_frame_rate_constrain_double_range(&frame_rate);
    if let Some(id) = id {
        let exact = ConstrainDomStringParameters::new();
        exact.set_exact_str(id);
        video.set_device_id_constrain_dom_string_parameters(&exact);
    }
    let wanted = MediaStreamConstraints::new();
    wanted.set_video(&video);
    let stream = JsFuture::from(devices.get_user_media_with_constraints(&wanted)?).await?;
    stream
        .unchecked_into::<MediaStream>()
        .get_video_tracks()
        .get(0)
        .dyn_into()
        .map_err(|_| "the camera gave no track".into())
}

/// Which way `track`'s camera faces, as its settings say (`facingMode`, which phones' browsers
/// give) or its name does; `None` where neither says.
fn facing(track: &MediaStreamTrack) -> Option<Facing> {
    match track.get_settings().get_facing_mode().as_deref() {
        Some("user") => return Some(Facing::Front),
        Some("environment") => return Some(Facing::Back),
        Some(_) | None => {}
    }
    let name = track.label().to_lowercase();
    let says = |words: &[&str]| {
        name.split(|letter: char| !letter.is_alphanumeric() && letter != '_')
            .any(|word| words.contains(&word))
    };
    match (says(&["front"]), says(&["back", "rear"])) {
        (true, false) => Some(Facing::Front),
        (false, true) => Some(Facing::Back),
        (true, true) | (false, false) => None,
    }
}
