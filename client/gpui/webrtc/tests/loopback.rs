//! Two of WebRTC's peer connections in one process, each from a factory of its own whose
//! microphone is a tone and whose speakers are measured: one sends its tone, the other must play
//! it. This proves the library links and carries sound through the shim, with no network beyond
//! this machine's loopback, no sound card, and no voice server.

#![cfg(webrtc_linked)]

use aspen_client_webrtc::{Audio, PlayedLevel, WebRtc};
use futures::executor::block_on;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use voice_client::peer_connection::{
    Configuration, ConnectionState, DataChannel, DataChannelObserver, DescriptionKind, Direction,
    IceCandidate, MediaKind, PeerConnectionFactory, PeerConnectionKind, PeerConnectionObserver,
    SessionDescription,
};

#[derive(Default)]
struct Heard {
    candidates: Mutex<Vec<IceCandidate>>,
    state: Mutex<Option<ConnectionState>>,
}

impl PeerConnectionObserver for Heard {
    fn connection_state_changed(&self, state: ConnectionState) {
        *self.state.lock().unwrap() = Some(state);
    }

    fn ice_candidate(&self, candidate: IceCandidate) {
        self.candidates.lock().unwrap().push(candidate);
    }

    fn data_channel_opened(&self, _channel: Arc<dyn DataChannel>) -> Arc<dyn DataChannelObserver> {
        unreachable!("no data channel is opened here")
    }
}

fn level() -> (Arc<Mutex<f64>>, PlayedLevel) {
    let loudest = Arc::new(Mutex::new(0.0_f64));
    let kept = loudest.clone();
    (
        loudest,
        Arc::new(move |rms| {
            let mut loudest = kept.lock().unwrap();
            *loudest = loudest.max(rms);
        }),
    )
}

#[test]
fn a_tone_sent_is_played_on_the_other_side() {
    let (_, sender_played) = level();
    let (heard_level, receiver_played) = level();
    let sender = WebRtc::new(Audio::Tone {
        hz: 440.0,
        played: sender_played,
    })
    .expect("the sender's WebRTC starts");
    let receiver = WebRtc::new(Audio::Tone {
        hz: 0.0,
        played: receiver_played,
    })
    .expect("the receiver's WebRTC starts");
    let (heard_a, heard_b) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    block_on(async {
        let a = sender
            .create(
                PeerConnectionKind::Call,
                Configuration::default(),
                heard_a.clone(),
            )
            .await
            .expect("a connection");
        let b = receiver
            .create(
                PeerConnectionKind::Call,
                Configuration::default(),
                heard_b.clone(),
            )
            .await
            .expect("a connection");
        let microphone = sender.open_microphone().expect("a microphone track");
        a.add_transceiver(
            MediaKind::Audio,
            Some(microphone),
            Direction::SendOnly,
            Some("tone".into()),
            Vec::new(),
        )
        .await
        .expect("a sending transceiver");
        let offer = a.create_offer(false).await.expect("an offer");
        a.set_local_description(SessionDescription {
            kind: DescriptionKind::Offer,
            sdp: offer.clone(),
        })
        .await
        .expect("the offer applies locally");
        b.set_remote_description(SessionDescription {
            kind: DescriptionKind::Offer,
            sdp: offer,
        })
        .await
        .expect("the offer applies remotely");
        let section = b.transceiver_by_mid("0").expect("the offer's section");
        b.set_direction(section, Direction::RecvOnly)
            .await
            .expect("the section receives");
        let answer = b.create_answer().await.expect("an answer");
        b.set_local_description(SessionDescription {
            kind: DescriptionKind::Answer,
            sdp: answer.clone(),
        })
        .await
        .expect("the answer applies locally");
        a.set_remote_description(SessionDescription {
            kind: DescriptionKind::Answer,
            sdp: answer,
        })
        .await
        .expect("the answer applies remotely");
        assert!(
            b.receiver_track(section).is_some(),
            "the section has a track"
        );

        let started = Instant::now();
        let (mut sent_a, mut sent_b) = (0, 0);
        loop {
            let from_a: Vec<IceCandidate> = heard_a.candidates.lock().unwrap()[sent_a..].to_vec();
            let from_b: Vec<IceCandidate> = heard_b.candidates.lock().unwrap()[sent_b..].to_vec();
            sent_a += from_a.len();
            sent_b += from_b.len();
            for candidate in from_a {
                b.add_ice_candidate(candidate)
                    .await
                    .expect("b takes a's candidate");
            }
            for candidate in from_b {
                a.add_ice_candidate(candidate)
                    .await
                    .expect("a takes b's candidate");
            }
            let connected = *heard_b.state.lock().unwrap() == Some(ConnectionState::Connected);
            if connected && *heard_level.lock().unwrap() > 0.05 {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "the tone was not played within 15 s: state {:?}, loudest {}",
                heard_b.state.lock().unwrap(),
                heard_level.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let stats = b
            .stats(voice_client::peer_connection::StatsOf::Connection)
            .await
            .expect("statistics");
        assert!(
            stats.contains("\"inbound-rtp\""),
            "the receiver counts what it received"
        );
        a.close();
        b.close();
        assert_eq!(a.connection_state(), ConnectionState::Closed);
    });
}
