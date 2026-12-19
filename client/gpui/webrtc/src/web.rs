//! The browser's WebRTC for the call engine, as `linked` is Google's library's: a call's
//! connection is the page's `RTCPeerConnection` (`connection`), its microphone is the browser's
//! (`microphone`), and what it receives plays through hidden `<audio>` elements (`playback`), as
//! the TypeScript client's `browserMedia.ts` has them. The browser opens, processes, and plays
//! the sound itself, and cancels the echo of everything the page plays.
//!
//! A page has one thread and its objects belong to it, while the engine's traits ask for `Send`:
//! [`SendWrapper`] answers that, and panics if the claim were ever false.

mod camera;
mod connection;
mod microphone;
mod playback;
mod video;

pub use microphone::MicrophoneError;
pub use video::VideoWatch;

use crate::{ScreenChoice, ScreenContent, ShareEvents, Shareable};
use send_wrapper::SendWrapper;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use voice_client::peer_connection::{PeerConnectionError, TrackId};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{AudioContext, AudioContextState, MediaDevices, MediaStreamTrack};

/// Settles once none of the app's sounds play, which a microphone let go of waits for before its
/// device closes (`microphone`).
pub type SoundsEnded = Box<dyn Fn() -> futures::future::LocalBoxFuture<'static, ()>>;

/// The page's side of every call made through it.
pub struct WebRtc(SendWrapper<Rc<Page>>);

struct Page {
    microphones: RefCell<HashMap<TrackId, microphone::Microphone>>,
    /// The cameras and screens open now.
    captures: RefCell<HashMap<TrackId, camera::Capture>>,
    /// Every video received now, whichever connection it comes on.
    received: RefCell<HashMap<TrackId, MediaStreamTrack>>,
    players: RefCell<HashMap<TrackId, playback::Player>>,
    /// What the microphone and every received track play through, open only while one of them
    /// uses it (`close_when_unused`), so each call opens its own. One left open between calls
    /// breaks Web Audio on iOS: once the app has gone to the background with nothing playing,
    /// WebKit stops running every audio context of the page, new ones too, as soon as anything
    /// plays through the one left open, until the app starts again.
    context: RefCell<Option<AudioContext>>,
    /// The id of the speaker chosen; `None` for the system's default.
    output: RefCell<Option<String>>,
    input_volume: Cell<f64>,
    sounds_ended: SoundsEnded,
}

impl WebRtc {
    pub fn new(sounds_ended: SoundsEnded) -> Arc<WebRtc> {
        Arc::new(WebRtc(SendWrapper::new(Rc::new(Page {
            microphones: RefCell::default(),
            captures: RefCell::default(),
            received: RefCell::default(),
            players: RefCell::default(),
            context: RefCell::default(),
            output: RefCell::default(),
            input_volume: Cell::new(1.),
            sounds_ended,
        }))))
    }

    /// Plays everything received through the speaker of this id, now and from now on, or the
    /// system's default; nothing in a browser that lets a page choose none (Safari).
    pub fn use_speaker(&self, id: Option<String>) {
        *self.0.output.borrow_mut() = id;
        self.0.route_players();
    }

    /// Scales what the microphone sends: 1 as captured, 0 silent, up to 2. Takes effect on one
    /// open now, and on every one opened after.
    pub fn set_input_volume(&self, gain: f64) {
        self.0.input_volume.set(gain);
        for microphone in self.0.microphones.borrow().values() {
            microphone.set_gain(gain);
        }
    }
}

impl WebRtc {
    pub fn open_screen(
        &self,
        _: ScreenChoice,
        _: ScreenContent,
        _: ShareEvents,
    ) -> Option<TrackId> {
        None
    }
}

/// This build shares no screen.
pub fn screen_picker_available() -> bool {
    false
}

/// This build shares no screen.
pub fn own_picker_available() -> bool {
    false
}

/// This build lists nothing to share.
pub fn shareable_sources() -> Option<Vec<Shareable>> {
    None
}

impl Page {
    /// The video of this name that the page sends or receives.
    fn track(&self, track: &TrackId) -> Option<MediaStreamTrack> {
        self.captured(track)
            .or_else(|| self.received.borrow().get(track).cloned())
    }

    /// The context, opened if none is, and woken if the browser suspended it; `None` in a browser
    /// without Web Audio, which plays and sends every track at its own level.
    fn context(&self) -> Option<AudioContext> {
        let mut held = self.context.borrow_mut();
        if held.is_none() {
            *held = AudioContext::new().ok();
        }
        let context = held.clone()?;
        if context.state() == AudioContextState::Suspended {
            quietly(context.resume());
        }
        Some(context)
    }

    fn close_when_unused(&self) {
        if self.microphones.borrow().is_empty()
            && self.players.borrow().is_empty()
            && let Some(context) = self.context.borrow_mut().take()
        {
            quietly(context.close());
        }
    }
}

/// A device belongs to the page until it is stopped, whoever still holds it.
impl Drop for Page {
    fn drop(&mut self) {
        for microphone in self.microphones.borrow().values() {
            microphone.stop();
        }
        let captures: Vec<TrackId> = self.captures.borrow().keys().cloned().collect();
        for track in captures {
            self.close_capture(&track);
        }
        if let Some(context) = self.context.borrow_mut().take() {
            quietly(context.close());
        }
    }
}

/// The browser's devices; `None` on a page it gives none to, as one served over plain HTTP.
pub fn media_devices() -> Option<MediaDevices> {
    let devices = web_sys::window()?.navigator().media_devices().ok()?;
    (!devices.is_undefined()).then_some(devices)
}

/// Lets `promise` settle unheard, so a refusal of it is not reported as one nobody handled.
fn quietly(promise: Result<js_sys::Promise, JsValue>) {
    if let Ok(promise) = promise {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = JsFuture::from(promise).await;
        });
    }
}

/// What a JavaScript failure says.
fn said(error: &JsValue) -> String {
    error
        .dyn_ref::<js_sys::Error>()
        .map(|error| format!("{}: {}", error.name(), error.message()))
        .or_else(|| error.as_string())
        .unwrap_or_else(|| format!("{error:?}"))
}

fn refused(error: JsValue) -> PeerConnectionError {
    PeerConnectionError(said(&error))
}

/// A listener of one of a page object's events, taken away when dropped.
struct Listening {
    target: web_sys::EventTarget,
    name: &'static str,
    listener: Closure<dyn FnMut(web_sys::Event)>,
}

impl Listening {
    fn to(
        target: &web_sys::EventTarget,
        name: &'static str,
        heard: impl FnMut(web_sys::Event) + 'static,
    ) -> Listening {
        let listener = Closure::new(heard);
        if let Err(error) =
            target.add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())
        {
            log::warn!("listening for {name}: {}", said(&error));
        }
        Listening {
            target: target.clone(),
            name,
            listener,
        }
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = self
            .target
            .remove_event_listener_with_callback(self.name, self.listener.as_ref().unchecked_ref());
    }
}
