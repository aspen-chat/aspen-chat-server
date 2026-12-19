//! The engine's peer connection over the page's `RTCPeerConnection`. Each method is the W3C
//! operation it is named for, and what crosses is JSON in the W3C's own shapes, which the engine's
//! records already have.

use super::{Listening, Page, WebRtc, refused};
use async_trait::async_trait;
use send_wrapper::SendWrapper;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use voice_client::peer_connection::{
    Configuration, ConnectionState, DataChannel, DataChannelObserver, DataChannelState,
    DescriptionKind, Direction, IceCandidate, MediaKind, PeerConnection, PeerConnectionError,
    PeerConnectionFactory, PeerConnectionKind, PeerConnectionObserver, SendEncoding,
    SenderParameters, SessionDescription, SignalingState, StatsOf, TrackId, TransceiverId,
};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    MessageEvent, RtcConfiguration, RtcDataChannel, RtcDataChannelEvent, RtcDataChannelState,
    RtcDataChannelType, RtcPeerConnection, RtcPeerConnectionIceEvent, RtcPeerConnectionState,
    RtcRtpTransceiver, RtcRtpTransceiverDirection, RtcSdpType, RtcSignalingState,
};

#[async_trait]
impl PeerConnectionFactory for WebRtc {
    async fn create(
        &self,
        _: PeerConnectionKind,
        configuration: Configuration,
        observer: Arc<dyn PeerConnectionObserver>,
    ) -> Result<Arc<dyn PeerConnection>, PeerConnectionError> {
        let rtc = RtcPeerConnection::new_with_configuration(&made_with(&configuration)?)
            .map_err(refused)?;
        let listening = listen(&rtc, observer);
        Ok(Arc::new(Connection(SendWrapper::new(Held {
            page: Rc::clone(&self.0),
            rtc,
            transceivers: RefCell::default(),
            volumes: RefCell::default(),
            receiving: RefCell::default(),
            _listening: listening,
        }))))
    }
}

struct Connection(SendWrapper<Held>);

struct Held {
    page: Rc<Page>,
    rtc: RtcPeerConnection,
    /// Every transceiver named to the engine, by its number. A stopped one leaves the browser's own
    /// list, so its place there names nothing.
    transceivers: RefCell<Vec<RtcRtpTransceiver>>,
    /// The volume the engine gave each transceiver's received track, played yet or not.
    volumes: RefCell<HashMap<TransceiverId, f64>>,
    /// The track of each transceiver that receives.
    receiving: RefCell<HashMap<TransceiverId, TrackId>>,
    _listening: [Listening; 3],
}

impl Drop for Held {
    fn drop(&mut self) {
        self.close();
    }
}

impl Held {
    fn close(&self) {
        for (_, track) in self.receiving.borrow_mut().drain() {
            self.page.lose(&track);
        }
        self.rtc.close();
    }

    /// The number of `transceiver`, given it now if it has none.
    fn number(&self, transceiver: &RtcRtpTransceiver) -> TransceiverId {
        let mut held = self.transceivers.borrow_mut();
        let place = held
            .iter()
            .position(|each| each == transceiver)
            .unwrap_or_else(|| {
                held.push(transceiver.clone());
                held.len() - 1
            });
        TransceiverId(u32::try_from(place).unwrap_or(u32::MAX))
    }

    fn all(&self) -> impl Iterator<Item = RtcRtpTransceiver> + use<> {
        self.rtc
            .get_transceivers()
            .into_iter()
            .map(JsCast::unchecked_into)
    }

    fn transceiver(&self, number: TransceiverId) -> Result<RtcRtpTransceiver, PeerConnectionError> {
        self.transceivers
            .borrow()
            .get(number.0 as usize)
            .cloned()
            .ok_or_else(|| PeerConnectionError(format!("there is no transceiver {}", number.0)))
    }

    /// Plays the sound and holds the video of each transceiver that receives now, and lets go of
    /// each that no longer does. Google's library plays what it receives itself; a page plays it.
    fn follow_received(&self) {
        for transceiver in self.all() {
            let receives = match transceiver.current_direction() {
                Some(
                    RtcRtpTransceiverDirection::Recvonly | RtcRtpTransceiverDirection::Sendrecv,
                ) => true,
                // Stopped, not negotiated yet, or a direction that receives nothing.
                _ => false,
            };
            let number = self.number(&transceiver);
            let held = self.receiving.borrow().get(&number).cloned();
            match (receives, held) {
                (true, None) => {
                    let track = transceiver.receiver().track();
                    let id = TrackId(track.id());
                    if track.kind() == "video" {
                        self.page.received.borrow_mut().insert(id.clone(), track);
                    } else {
                        let volume = self.volumes.borrow().get(&number).copied().unwrap_or(1.);
                        self.page.play(id.clone(), &track, volume);
                    }
                    self.receiving.borrow_mut().insert(number, id);
                }
                (false, Some(id)) => {
                    self.receiving.borrow_mut().remove(&number);
                    self.page.lose(&id);
                }
                (true, Some(_)) | (false, None) => {}
            }
        }
    }
}

/// `configuration` as the browser takes it, with every section on one transport and RTCP
/// multiplexed, as the engine's connections always are.
fn made_with(configuration: &Configuration) -> Result<RtcConfiguration, PeerConnectionError> {
    let made: RtcConfiguration = w3c(configuration)?;
    for (policy, value) in [("bundlePolicy", "max-bundle"), ("rtcpMuxPolicy", "require")] {
        js_sys::Reflect::set(&made, &policy.into(), &value.into()).map_err(refused)?;
    }
    Ok(made)
}

/// Tells `observer` what the connection says without being asked.
fn listen(rtc: &RtcPeerConnection, observer: Arc<dyn PeerConnectionObserver>) -> [Listening; 3] {
    let (states, candidates) = (observer.clone(), observer.clone());
    let changed = rtc.clone();
    [
        Listening::to(rtc, "connectionstatechange", move |_| {
            states.connection_state_changed(connection_state(changed.connection_state()));
        }),
        Listening::to(rtc, "icecandidate", move |event| {
            let event: RtcPeerConnectionIceEvent = event.unchecked_into();
            // No candidate at all is the end of them.
            let Some(candidate) = event.candidate() else {
                return;
            };
            match read::<IceCandidate>(&candidate.to_json()) {
                Ok(candidate) => candidates.ice_candidate(candidate),
                Err(error) => log::error!("a candidate does not read: {error}"),
            }
        }),
        Listening::to(rtc, "datachannel", move |event| {
            let event: RtcDataChannelEvent = event.unchecked_into();
            let channel = Channel::new(event.channel());
            // Listened to before this event is over, so before any message is told of.
            let heard = observer.data_channel_opened(channel.clone());
            channel.0.listen(heard);
        }),
    ]
}

#[async_trait]
impl PeerConnection for Connection {
    async fn create_offer(&self, ice_restart: bool) -> Result<String, PeerConnectionError> {
        let options = w3c(&serde_json::json!({ "iceRestart": ice_restart }))?;
        sdp_of(settled(self.0.rtc.create_offer_with_rtc_offer_options(&options)).await?)
    }

    async fn create_answer(&self) -> Result<String, PeerConnectionError> {
        sdp_of(settled(self.0.rtc.create_answer()).await?)
    }

    async fn set_local_description(
        &self,
        description: SessionDescription,
    ) -> Result<(), PeerConnectionError> {
        settled(self.0.rtc.set_local_description(&w3c(&description)?)).await?;
        self.0.follow_received();
        Ok(())
    }

    async fn set_remote_description(
        &self,
        description: SessionDescription,
    ) -> Result<(), PeerConnectionError> {
        settled(self.0.rtc.set_remote_description(&w3c(&description)?)).await?;
        self.0.follow_received();
        Ok(())
    }

    async fn add_ice_candidate(&self, candidate: IceCandidate) -> Result<(), PeerConnectionError> {
        let candidate = w3c(&candidate)?;
        settled(
            self.0
                .rtc
                .add_ice_candidate_with_opt_rtc_ice_candidate_init(Some(&candidate)),
        )
        .await?;
        Ok(())
    }

    async fn create_data_channel(
        &self,
        label: String,
        observer: Arc<dyn DataChannelObserver>,
    ) -> Result<Arc<dyn DataChannel>, PeerConnectionError> {
        let channel = Channel::new(self.0.rtc.create_data_channel(&label));
        channel.0.listen(observer);
        Ok(channel)
    }

    fn local_description(&self) -> Option<SessionDescription> {
        let held = self.0.rtc.local_description()?;
        let kind = match held.type_() {
            RtcSdpType::Offer => DescriptionKind::Offer,
            RtcSdpType::Answer => DescriptionKind::Answer,
            // Neither is asked for, nor is a kind this build does not know.
            _ => return None,
        };
        Some(SessionDescription {
            kind,
            sdp: held.sdp(),
        })
    }

    fn signaling_state(&self) -> SignalingState {
        match self.0.rtc.signaling_state() {
            RtcSignalingState::Stable => SignalingState::Stable,
            RtcSignalingState::HaveLocalOffer => SignalingState::HaveLocalOffer,
            RtcSignalingState::HaveRemoteOffer => SignalingState::HaveRemoteOffer,
            RtcSignalingState::HaveLocalPranswer => SignalingState::HaveLocalPranswer,
            RtcSignalingState::HaveRemotePranswer => SignalingState::HaveRemotePranswer,
            // A state this build does not know is one nothing can be negotiated in.
            _ => SignalingState::Closed,
        }
    }

    /// A page cannot name the stream a track goes in, so `stream_id` is not used.
    async fn add_transceiver(
        &self,
        kind: MediaKind,
        track: Option<TrackId>,
        direction: Direction,
        _: Option<String>,
        send_encodings: Vec<SendEncoding>,
    ) -> Result<TransceiverId, PeerConnectionError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Init {
            direction: Direction,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            send_encodings: Vec<SendEncoding>,
        }
        let init = w3c(&Init {
            direction,
            send_encodings,
        })?;
        let track = track.map(|track| self.sendable(&track)).transpose()?;
        let added = match &track {
            Some(track) => self
                .0
                .rtc
                .add_transceiver_with_media_stream_track_and_init(track, &init),
            None => self.0.rtc.add_transceiver_with_str_and_init(
                match kind {
                    MediaKind::Audio => "audio",
                    MediaKind::Video => "video",
                },
                &init,
            ),
        };
        Ok(self.0.number(&added))
    }

    fn transceiver_mid(&self, transceiver: TransceiverId) -> Option<String> {
        self.0.transceiver(transceiver).ok()?.mid()
    }

    fn transceiver_by_mid(&self, mid: &str) -> Option<TransceiverId> {
        let found = self
            .0
            .all()
            .find(|transceiver| transceiver.mid().as_deref() == Some(mid))?;
        Some(self.0.number(&found))
    }

    async fn set_direction(
        &self,
        transceiver: TransceiverId,
        direction: Direction,
    ) -> Result<(), PeerConnectionError> {
        self.0
            .transceiver(transceiver)?
            .set_direction(match direction {
                Direction::SendRecv => RtcRtpTransceiverDirection::Sendrecv,
                Direction::SendOnly => RtcRtpTransceiverDirection::Sendonly,
                Direction::RecvOnly => RtcRtpTransceiverDirection::Recvonly,
                Direction::Inactive => RtcRtpTransceiverDirection::Inactive,
            });
        Ok(())
    }

    async fn stop_transceiver(
        &self,
        transceiver: TransceiverId,
    ) -> Result<(), PeerConnectionError> {
        self.0.transceiver(transceiver)?.stop();
        self.0.follow_received();
        Ok(())
    }

    async fn remove_track(&self, transceiver: TransceiverId) -> Result<(), PeerConnectionError> {
        let sender = self.0.transceiver(transceiver)?.sender();
        self.0.rtc.remove_track(&sender);
        Ok(())
    }

    async fn replace_track(
        &self,
        transceiver: TransceiverId,
        track: Option<TrackId>,
    ) -> Result<(), PeerConnectionError> {
        let track = track.map(|track| self.sendable(&track)).transpose()?;
        let sender = self.0.transceiver(transceiver)?.sender();
        settled(sender.replace_track(track.as_ref())).await?;
        Ok(())
    }

    async fn sender_parameters(
        &self,
        transceiver: TransceiverId,
    ) -> Result<SenderParameters, PeerConnectionError> {
        let sender = self.0.transceiver(transceiver)?.sender();
        let mut rest: serde_json::Map<String, serde_json::Value> = read(&sender.get_parameters())?;
        let encodings = rest
            .remove("encodings")
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| PeerConnectionError(error.to_string()))?
            .unwrap_or_default();
        Ok(SenderParameters {
            encodings,
            rest: rest.into(),
        })
    }

    async fn set_sender_parameters(
        &self,
        transceiver: TransceiverId,
        parameters: SenderParameters,
    ) -> Result<(), PeerConnectionError> {
        let SenderParameters { encodings, rest } = parameters;
        let mut whole = match rest {
            serde_json::Value::Object(whole) => whole,
            _ => return Err(PeerConnectionError("the parameters are no object".into())),
        };
        let encodings = serde_json::to_value(encodings)
            .map_err(|error| PeerConnectionError(error.to_string()))?;
        whole.insert("encodings".into(), encodings);
        let sender = self.0.transceiver(transceiver)?.sender();
        settled(sender.set_parameters_with_parameters(&w3c(&whole)?)).await?;
        Ok(())
    }

    fn receiver_track(&self, transceiver: TransceiverId) -> Option<TrackId> {
        Some(TrackId(
            self.0
                .transceiver(transceiver)
                .ok()?
                .receiver()
                .track()
                .id(),
        ))
    }

    async fn set_receiver_volume(
        &self,
        transceiver: TransceiverId,
        volume: f64,
    ) -> Result<(), PeerConnectionError> {
        self.0.volumes.borrow_mut().insert(transceiver, volume);
        if let Some(track) = self.0.receiving.borrow().get(&transceiver) {
            self.0.page.set_volume(track, volume);
        }
        Ok(())
    }

    async fn set_configuration(
        &self,
        configuration: Configuration,
    ) -> Result<(), PeerConnectionError> {
        self.0
            .rtc
            .set_configuration_with_configuration(&made_with(&configuration)?)
            .map_err(refused)
    }

    async fn stats(&self, of: StatsOf) -> Result<String, PeerConnectionError> {
        let asked = match of {
            StatsOf::Connection => self.0.rtc.get_stats(),
            StatsOf::Sender(transceiver) => self.0.transceiver(transceiver)?.sender().get_stats(),
            StatsOf::Receiver(transceiver) => {
                self.0.transceiver(transceiver)?.receiver().get_stats()
            }
        };
        // A report is read as a map is, of its objects by id.
        let report: js_sys::Map = settled(asked).await?.unchecked_into();
        let objects = js_sys::Array::new();
        report.for_each(&mut |object, _| {
            objects.push(&object);
        });
        text_of(&objects)
    }

    fn connection_state(&self) -> ConnectionState {
        connection_state(self.0.rtc.connection_state())
    }

    fn close(&self) {
        self.0.close();
    }
}

impl Connection {
    /// The page's track of this name, which a connection can send.
    fn sendable(&self, track: &TrackId) -> Result<web_sys::MediaStreamTrack, PeerConnectionError> {
        self.0
            .page
            .microphone(track)
            .or_else(|| self.0.page.captured(track))
            .ok_or_else(|| PeerConnectionError(format!("no track {} is open", track.0)))
    }
}

fn connection_state(state: RtcPeerConnectionState) -> ConnectionState {
    match state {
        RtcPeerConnectionState::New => ConnectionState::New,
        RtcPeerConnectionState::Connecting => ConnectionState::Connecting,
        RtcPeerConnectionState::Connected => ConnectionState::Connected,
        RtcPeerConnectionState::Disconnected => ConnectionState::Disconnected,
        RtcPeerConnectionState::Failed => ConnectionState::Failed,
        // A state this build does not know is one nothing is heard through.
        _ => ConnectionState::Closed,
    }
}

struct Channel(SendWrapper<HeldChannel>);

struct HeldChannel {
    rtc: RtcDataChannel,
    listening: RefCell<Vec<Listening>>,
}

impl Channel {
    fn new(rtc: RtcDataChannel) -> Arc<Channel> {
        rtc.set_binary_type(RtcDataChannelType::Arraybuffer);
        Arc::new(Channel(SendWrapper::new(HeldChannel {
            rtc,
            listening: RefCell::default(),
        })))
    }
}

impl HeldChannel {
    fn listen(&self, observer: Arc<dyn DataChannelObserver>) {
        let mut listening: Vec<Listening> = ["open", "closing", "close"]
            .into_iter()
            .map(|name| {
                let (observer, rtc) = (observer.clone(), self.rtc.clone());
                Listening::to(&self.rtc, name, move |_| {
                    observer.state_changed(channel_state(rtc.ready_state()));
                })
            })
            .collect();
        let low = observer.clone();
        listening.push(Listening::to(&self.rtc, "bufferedamountlow", move |_| {
            low.buffered_amount_low();
        }));
        listening.push(Listening::to(&self.rtc, "message", move |event| {
            let data = event.unchecked_into::<MessageEvent>().data();
            match data.as_string() {
                Some(text) => observer.text(text),
                None => observer.binary(js_sys::Uint8Array::new(&data).to_vec()),
            }
        }));
        *self.listening.borrow_mut() = listening;
    }
}

fn channel_state(state: RtcDataChannelState) -> DataChannelState {
    match state {
        RtcDataChannelState::Connecting => DataChannelState::Connecting,
        RtcDataChannelState::Open => DataChannelState::Open,
        RtcDataChannelState::Closing => DataChannelState::Closing,
        // A state this build does not know is one nothing can be sent in.
        _ => DataChannelState::Closed,
    }
}

impl DataChannel for Channel {
    fn send_binary(&self, data: Vec<u8>) -> Result<(), PeerConnectionError> {
        self.0.rtc.send_with_u8_array(&data).map_err(refused)
    }

    fn send_text(&self, text: String) -> Result<(), PeerConnectionError> {
        self.0.rtc.send_with_str(&text).map_err(refused)
    }

    fn buffered_amount(&self) -> u64 {
        self.0.rtc.buffered_amount().into()
    }

    fn set_buffered_amount_low_threshold(&self, bytes: u64) {
        self.0
            .rtc
            .set_buffered_amount_low_threshold(u32::try_from(bytes).unwrap_or(u32::MAX));
    }

    fn state(&self) -> DataChannelState {
        channel_state(self.0.rtc.ready_state())
    }

    fn close(&self) {
        self.0.rtc.close();
    }
}

/// `promise` settled, as a future a trait's `Send` method can wait on.
async fn settled(promise: js_sys::Promise) -> Result<JsValue, PeerConnectionError> {
    SendWrapper::new(JsFuture::from(promise))
        .await
        .map_err(refused)
}

/// `value`, whose JSON is a W3C dictionary's, as that dictionary.
fn w3c<T: JsCast>(value: &impl Serialize) -> Result<T, PeerConnectionError> {
    let text =
        serde_json::to_string(value).map_err(|error| PeerConnectionError(error.to_string()))?;
    js_sys::JSON::parse(&text)
        .map(JsCast::unchecked_into)
        .map_err(refused)
}

fn text_of(value: &JsValue) -> Result<String, PeerConnectionError> {
    js_sys::JSON::stringify(value)
        .map(String::from)
        .map_err(refused)
}

fn read<T: DeserializeOwned>(value: &JsValue) -> Result<T, PeerConnectionError> {
    serde_json::from_str(&text_of(value)?).map_err(|error| PeerConnectionError(error.to_string()))
}

fn sdp_of(description: JsValue) -> Result<String, PeerConnectionError> {
    description
        .unchecked_into::<web_sys::RtcSessionDescriptionInit>()
        .get_sdp()
        .ok_or_else(|| PeerConnectionError("the description has no SDP".into()))
}
