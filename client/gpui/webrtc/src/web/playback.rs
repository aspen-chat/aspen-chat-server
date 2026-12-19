//! What a call receives, played: a hidden `<audio>` element per track, in the document so the
//! browser's autoplay rules see an element playing per track, through a gain node where the
//! browser has Web Audio, since an element's own volume stops at 1 and a quiet person needs more.

use super::{Page, quietly, said};
use std::rc::Rc;
use voice_client::peer_connection::TrackId;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AudioContext, GainNode, HtmlAudioElement, HtmlMediaElement, MediaStream,
    MediaStreamAudioSourceNode, MediaStreamTrack,
};

/// One playing track.
pub(super) struct Player {
    audio: HtmlAudioElement,
    scaled: Option<Scaled>,
}

struct Scaled {
    /// The received stream itself, playing muted. Chromium feeds a track WebRTC received into Web
    /// Audio only while that track also plays through a media element; without one the graph hears
    /// silence, while Firefox needs none. Playing it muted is heard nowhere.
    pull: HtmlAudioElement,
    source: MediaStreamAudioSourceNode,
    gain: GainNode,
}

impl Player {
    fn set_volume(&self, volume: f64) {
        match &self.scaled {
            Some(scaled) => scaled.gain.gain().set_value(volume as f32),
            None => self.audio.set_volume(volume.min(1.)),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Some(Scaled { pull, source, gain }) = &self.scaled {
            let _ = source.disconnect();
            let _ = gain.disconnect();
            pull.set_src_object(None);
        }
        self.audio.set_src_object(None);
        self.audio.remove();
    }
}

impl Page {
    /// Plays `track` at `volume` from now on.
    pub(super) fn play(self: &Rc<Self>, id: TrackId, track: &MediaStreamTrack, volume: f64) {
        let player = match self.player(&id, track) {
            Ok(player) => player,
            Err(error) => {
                log::error!("a received track cannot be played: {}", said(&error));
                return self.close_when_unused();
            }
        };
        player.set_volume(volume);
        let audio = player.audio.clone();
        self.players.borrow_mut().insert(id, player);
        let page = Rc::clone(self);
        wasm_bindgen_futures::spawn_local(async move {
            page.route(&audio).await;
            quietly(audio.play());
        });
    }

    fn player(&self, id: &TrackId, track: &MediaStreamTrack) -> Result<Player, JsValue> {
        let document = web_sys::window()
            .and_then(|window| window.document())
            .ok_or("this page has no document")?;
        let audio: HtmlAudioElement = document.create_element("audio")?.unchecked_into();
        audio.set_autoplay(true);
        audio.set_hidden(true);
        audio.set_attribute("data-voice-track", &id.0)?;
        let stream = MediaStream::new_with_tracks(&js_sys::Array::of1(track))?;
        let scaled = match self.context() {
            Some(context) => {
                let (scaled, output) = scaled(&context, &stream)?;
                audio.set_src_object(Some(&output));
                Some(scaled)
            }
            None => {
                audio.set_src_object(Some(&stream));
                None
            }
        };
        document
            .body()
            .ok_or("this page has no body")?
            .append_child(&audio)?;
        Ok(Player { audio, scaled })
    }

    /// Lets go of a track that is received no longer.
    pub(super) fn lose(&self, id: &TrackId) {
        self.received.borrow_mut().remove(id);
        if self.players.borrow_mut().remove(id).is_some() {
            self.close_when_unused();
        }
    }

    pub(super) fn set_volume(&self, id: &TrackId, volume: f64) {
        if let Some(player) = self.players.borrow().get(id) {
            player.set_volume(volume);
        }
    }

    /// Moves every track playing to the speaker chosen.
    pub(super) fn route_players(self: &Rc<Self>) {
        for player in self.players.borrow().values() {
            let (page, audio) = (Rc::clone(self), player.audio.clone());
            wasm_bindgen_futures::spawn_local(async move { page.route(&audio).await });
        }
    }

    /// Plays `audio` through the speaker chosen. One that is gone or refused leaves it playing
    /// through the default.
    async fn route(&self, audio: &HtmlMediaElement) {
        let id = self.output.borrow().clone().unwrap_or_default();
        // `web-sys` does not name `setSinkId` as stable, and Safari has none.
        let set = js_sys::Reflect::get(audio, &"setSinkId".into())
            .ok()
            .and_then(|set| set.dyn_into::<js_sys::Function>().ok());
        let Some(set) = set else {
            return;
        };
        if let Ok(promise) = set.call1(audio, &id.into())
            && let Err(error) = JsFuture::from(js_sys::Promise::from(promise)).await
        {
            log::warn!("the speaker chosen refused the call: {}", said(&error));
        }
    }
}

/// `stream` through a gain node, and what comes out.
fn scaled(context: &AudioContext, stream: &MediaStream) -> Result<(Scaled, MediaStream), JsValue> {
    let pull = HtmlAudioElement::new()?;
    pull.set_muted(true);
    pull.set_src_object(Some(stream));
    quietly(pull.play());
    let source = context.create_media_stream_source(stream)?;
    let gain = context.create_gain()?;
    let destination = context.create_media_stream_destination()?;
    source.connect_with_audio_node(&gain)?;
    gain.connect_with_audio_node(&destination)?;
    let output = destination.stream();
    Ok((Scaled { pull, source, gain }, output))
}
