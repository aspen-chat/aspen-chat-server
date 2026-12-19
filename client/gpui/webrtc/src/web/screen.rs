//! A shared screen through `getDisplayMedia`, as `browserMedia.ts` captures one.

use super::microphone::named;
use super::{Page, WebRtc, media_devices, said};
use std::rc::Rc;
use voice_client::peer_connection::TrackId;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    ConstrainDoubleRange, ConstrainLongRange, DisplayMediaStreamConstraints, MediaStream,
    MediaStreamTrack, MediaTrackConstraints,
};

/// The most a screen is captured at: 4K at 60 frames a second, the best it gives, which the
/// encoder and each viewer's bandwidth then carry as far as they can.
const WIDTH: i32 = 3840;
const HEIGHT: i32 = 2160;
const FRAME_RATE: f64 = 60.;

/// What the user shared.
#[derive(Clone, Debug)]
pub struct Screen {
    pub picture: TrackId,
    /// The sound of the tab, window, or system, where the browser captures it and the user
    /// shared it. It closes with the picture.
    pub sound: Option<TrackId>,
}

/// Why no screen is shared.
#[derive(Debug)]
pub enum ScreenError {
    /// The user closed the browser's picker, or the system forbids the browser to capture.
    Declined,
    /// The browser says it cannot capture one here.
    Unsupported,
    /// Anything else, as the browser says it.
    Failed(String),
}

impl WebRtc {
    /// Has the browser ask the user for a screen, a window, or a tab. It asks at once, not when the
    /// future is first polled, since a browser refuses a page that asks outside a press.
    pub fn open_screen(&self) -> impl Future<Output = Result<Screen, ScreenError>> + use<> {
        let page: Rc<Page> = Rc::clone(&self.0);
        let asked = ask();
        async move {
            let captured = async {
                JsFuture::from(asked?)
                    .await
                    .map(|stream| stream.unchecked_into::<MediaStream>())
            };
            let stream = captured.await.map_err(|error| {
                if named(&error, "NotAllowedError") {
                    ScreenError::Declined
                } else if named(&error, "NotSupportedError") {
                    ScreenError::Unsupported
                } else {
                    ScreenError::Failed(said(&error))
                }
            })?;
            let track = |tracks: js_sys::Array| tracks.get(0).dyn_into::<MediaStreamTrack>().ok();
            let sound = track(stream.get_audio_tracks());
            let Some(picture) = track(stream.get_video_tracks()) else {
                if let Some(sound) = sound {
                    sound.stop();
                }
                return Err(ScreenError::Failed("no picture was captured".to_owned()));
            };
            // Some capturers hand back a track made without the request's constraints; asked again,
            // it takes them, and one that refuses is shared as it is.
            if let Ok(applied) = picture.apply_constraints_with_constraints(&quality()) {
                let _ = JsFuture::from(applied).await;
            }
            let picture = page.keep(picture);
            let sound = sound.map(|sound| page.keep(sound));
            if let Some(sound) = &sound {
                page.keep_with(&picture, sound.clone());
            }
            Ok(Screen { picture, sound })
        }
    }
}

/// Whether the browser captures screens at all, which those of phones do not.
pub fn screen_capture_available() -> bool {
    media_devices().is_some_and(|devices| {
        js_sys::Reflect::get(&devices, &"getDisplayMedia".into())
            .is_ok_and(|method| method.is_function())
    })
}

fn ask() -> Result<js_sys::Promise, JsValue> {
    let devices = media_devices().ok_or("this page is given no devices")?;
    let wanted = DisplayMediaStreamConstraints::new();
    wanted.set_video(&quality());
    // A shared tab or window can bring its sound, where the browser captures it.
    wanted.set_audio(&JsValue::TRUE);
    devices.get_display_media_with_constraints(&wanted)
}

fn quality() -> MediaTrackConstraints {
    let within = |most: i32| {
        let range = ConstrainLongRange::new();
        range.set_max(most);
        range
    };
    let frame_rate = ConstrainDoubleRange::new();
    frame_rate.set_ideal(FRAME_RATE);
    frame_rate.set_max(FRAME_RATE);
    let quality = MediaTrackConstraints::new();
    quality.set_width_constrain_long_range(&within(WIDTH));
    quality.set_height_constrain_long_range(&within(HEIGHT));
    quality.set_frame_rate_constrain_double_range(&frame_rate);
    quality
}
