//! The microphone through `getUserMedia`, sent through a gain node, so it can go out louder or
//! quieter than captured, the browser's own processing (echo cancellation and the rest) having
//! run on the capture.

use super::{Page, WebRtc, media_devices, said};
use std::rc::Rc;
use voice_client::peer_connection::TrackId;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    ConstrainDomStringParameters, DomException, GainNode, MediaStream, MediaStreamAudioSourceNode,
    MediaStreamConstraints, MediaStreamTrack, MediaTrackConstraints,
};

/// Why no microphone opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicrophoneError {
    /// The user or the system refused it to the page.
    Denied,
    /// There is none.
    Absent,
    /// What the browser says of it.
    Failed(String),
}

impl From<JsValue> for MicrophoneError {
    fn from(error: JsValue) -> MicrophoneError {
        if named(&error, "NotAllowedError") || named(&error, "SecurityError") {
            MicrophoneError::Denied
        } else if named(&error, "NotFoundError") {
            MicrophoneError::Absent
        } else {
            MicrophoneError::Failed(said(&error))
        }
    }
}

/// A microphone open now; two are while one replaces the other.
pub(super) struct Microphone {
    /// What the capture gives, whose stop closes the device.
    captured: MediaStreamTrack,
    /// What the call sends.
    sent: MediaStreamTrack,
    /// `None` without Web Audio: the capture is sent as it is, at its own level.
    scaled: Option<(MediaStreamAudioSourceNode, GainNode)>,
}

impl Microphone {
    pub(super) fn set_gain(&self, gain: f64) {
        if let Some((_, node)) = &self.scaled {
            node.gain().set_value(gain as f32);
        }
    }

    pub(super) fn stop(&self) {
        self.sent.stop();
        self.captured.stop();
    }
}

impl WebRtc {
    /// Opens the microphone of this id, or the system's default, which asks the user where they
    /// have not allowed it.
    pub async fn open_microphone(&self, id: Option<&str>) -> Result<TrackId, MicrophoneError> {
        let page: Rc<Page> = Rc::clone(&self.0);
        let captured = match capture(id).await {
            // A remembered microphone that is unplugged is no reason to refuse the call.
            Err(error) if id.is_some() && named(&error, "OverconstrainedError") => {
                capture(None).await
            }
            captured => captured,
        }?;
        let microphone = page.scaled(captured);
        let track = TrackId(microphone.sent.id());
        page.microphones
            .borrow_mut()
            .insert(track.clone(), microphone);
        Ok(track)
    }

    /// Lets go of a microphone, camera, or screen this opened. A microphone's device closes once
    /// the app's sounds have ended: while a capture with echo cancellation is open, Chromium mixes everything the
    /// page plays, so it can take that out of what the microphone hears, and when the last such
    /// capture closes it takes the page's outputs out of that mix, which a sound playing then
    /// (the one that says the user left the call) is heard to click in. A sound the close leads
    /// to is asked for in the same task, so the wait starts in the next.
    pub fn close_track(&self, track: &TrackId) {
        if self.0.close_capture(track) {
            return;
        }
        let Some(microphone) = self.0.microphones.borrow_mut().remove(track) else {
            return;
        };
        microphone.sent.stop();
        if let Some((source, node)) = &microphone.scaled {
            let _ = source.disconnect();
            let _ = node.disconnect();
        }
        self.0.close_when_unused();
        let page: Rc<Page> = Rc::clone(&self.0);
        wasm_bindgen_futures::spawn_local(async move {
            next_task().await;
            (page.sounds_ended)().await;
            microphone.captured.stop();
        });
    }
}

impl Page {
    /// The track of a microphone open now, which a connection sends.
    pub(super) fn microphone(&self, track: &TrackId) -> Option<MediaStreamTrack> {
        Some(self.microphones.borrow().get(track)?.sent.clone())
    }

    fn scaled(&self, captured: MediaStreamTrack) -> Microphone {
        let gain = self.input_volume.get() as f32;
        let scaled = self.context().and_then(|context| {
            let stream = MediaStream::new_with_tracks(&js_sys::Array::of1(&captured)).ok()?;
            let source = context.create_media_stream_source(&stream).ok()?;
            let node = context.create_gain().ok()?;
            node.gain().set_value(gain);
            let destination = context.create_media_stream_destination().ok()?;
            source.connect_with_audio_node(&node).ok()?;
            node.connect_with_audio_node(&destination).ok()?;
            let sent: MediaStreamTrack = destination
                .stream()
                .get_audio_tracks()
                .get(0)
                .dyn_into()
                .ok()?;
            Some((sent, (source, node)))
        });
        match scaled {
            Some((sent, nodes)) => Microphone {
                captured,
                sent,
                scaled: Some(nodes),
            },
            None => {
                self.close_when_unused();
                Microphone {
                    sent: captured.clone(),
                    captured,
                    scaled: None,
                }
            }
        }
    }
}

async fn capture(id: Option<&str>) -> Result<MediaStreamTrack, JsValue> {
    let devices = media_devices().ok_or("this page is given no devices")?;
    let audio = MediaTrackConstraints::new();
    audio.set_echo_cancellation_bool(true);
    audio.set_noise_suppression_bool(true);
    audio.set_auto_gain_control_bool(true);
    if let Some(id) = id {
        let exact = ConstrainDomStringParameters::new();
        exact.set_exact_str(id);
        audio.set_device_id_constrain_dom_string_parameters(&exact);
    }
    let wanted = MediaStreamConstraints::new();
    wanted.set_audio(&audio);
    let stream = JsFuture::from(devices.get_user_media_with_constraints(&wanted)?).await?;
    let stream: MediaStream = stream.unchecked_into();
    stream
        .get_audio_tracks()
        .get(0)
        .dyn_into()
        .map_err(|_| "the microphone gave no track".into())
}

/// Whether `error` is the `DOMException` of this name.
pub(super) fn named(error: &JsValue, name: &str) -> bool {
    error
        .dyn_ref::<DomException>()
        .is_some_and(|error| error.name() == name)
}

/// Settles in the page's next task, past everything this one does.
async fn next_task() {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 0);
        }
    });
    let _ = JsFuture::from(promise).await;
}
