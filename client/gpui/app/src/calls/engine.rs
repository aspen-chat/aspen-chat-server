//! One account's call engine: `voice_client::engine::Engine` on the desktop's network, WebRTC,
//! and files, acting as the account's session, and the microphone it sends. The engine runs on
//! a thread of its own and tells `observer` of each snapshot there; everything here is called
//! on the UI thread, where the account's `Client` lives.

use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_client_io::call::{CallCredentials, CallNetwork, PathFiles};
use aspen_client_webrtc::{Audio, WebRtc};
use aspen_wire::ChannelId;
use futures::future::LocalBoxFuture;
use std::cell::RefCell;
use std::sync::Arc;
use voice_client::call::{Options, Platform};
use voice_client::engine::Engine;
use voice_client::peer_connection::TrackId;
use voice_client::state::{CallObserver, CallState};

pub struct CallEngine {
    engine: Engine,
    webrtc: Arc<WebRtc>,
    /// The microphone this side opened and gave the engine, closed once the engine lets it go
    /// or the call is left, so the system shows the microphone in use only during a call.
    microphone: RefCell<Option<Microphone>>,
}

struct Microphone {
    track: TrackId,
    /// Whether a snapshot has shown the engine holding it. Until one has, a snapshot without it
    /// is from before it was given, not the engine letting it go.
    held: bool,
}

impl CallEngine {
    /// Starts an engine acting as `client`'s session, with `audio` as its microphone and
    /// speakers. The future answers the engine's asks for the session token, and must run on
    /// this thread for as long as the engine does; it ends once the engine has.
    pub fn start(
        io: &Io,
        client: &Client,
        audio: Audio,
        observer: Arc<dyn CallObserver>,
    ) -> Result<(CallEngine, LocalBoxFuture<'static, ()>), String> {
        let webrtc = WebRtc::new(audio)?;
        let network = CallNetwork::new(io)?;
        let (credentials, answering) = CallCredentials::new(client.clone());
        let engine = Engine::start(
            Platform {
                http: network.clone(),
                sockets: network,
                peer_connections: webrtc.clone(),
                files: PathFiles::new(io),
            },
            Options {
                api_url: client.base_url().to_owned(),
                credentials,
                loopback_plain_text: client.loopback_plain_text(),
                random: Box::new(Options::system_random),
            },
            observer,
        );
        Ok((
            CallEngine {
                engine,
                webrtc,
                microphone: RefCell::new(None),
            },
            answering,
        ))
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Joins `channel`'s call, leaving any other, with the microphone opened first if it is not
    /// already. A microphone that cannot be opened is no microphone, and the engine says so if
    /// the channel lets the user speak.
    pub fn join(&self, channel: ChannelId) {
        let mut microphone = self.microphone.borrow_mut();
        if microphone.is_none() {
            let track = self.webrtc.open_microphone();
            self.engine.set_microphone(track.clone());
            *microphone = track.map(|track| Microphone { track, held: false });
        }
        self.engine.join(channel.0);
    }

    /// Leaves the call, and closes the microphone.
    pub fn leave(&self) {
        self.engine.leave();
        self.engine.set_microphone(None);
        if let Some(microphone) = self.microphone.borrow_mut().take() {
            self.webrtc.close_track(&microphone.track);
        }
    }

    /// Follows a snapshot of the engine's: a microphone it has let go of, since the call joined
    /// does not let the user speak, is closed.
    pub fn observe(&self, state: &CallState) {
        let mut microphone = self.microphone.borrow_mut();
        let Some(held) = microphone.as_mut() else {
            return;
        };
        if state.microphone.as_ref() == Some(&held.track) {
            held.held = true;
        } else if held.held
            && let Some(microphone) = microphone.take()
        {
            self.webrtc.close_track(&microphone.track);
        }
    }

    pub fn webrtc(&self) -> &Arc<WebRtc> {
        &self.webrtc
    }
}
