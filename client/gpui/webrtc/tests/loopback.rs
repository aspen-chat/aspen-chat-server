//! Two of WebRTC's peer connections in one process, each from a factory of its own whose
//! microphone is a tone and whose speakers are measured: one sends its tone, or a generated
//! picture, and the other must play it. This proves the library links and carries sound and video
//! through the shim, with no network beyond this machine's loopback, no sound card, no camera, and
//! no voice server.

#![cfg(webrtc_linked)]

use aspen_client_webrtc::{
    Audio, CameraChoice, CameraError, H264Library, PlayedLevel, ScreenChoice, ScreenContent,
    ShareState, Speaker, VideoCodecs, VideoFrame, WebRtc,
};
use futures::executor::block_on;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use voice_client::peer_connection::{
    Configuration, ConnectionState, DataChannel, DataChannelObserver, DescriptionKind, Direction,
    IceCandidate, MediaKind, PeerConnection, PeerConnectionFactory, PeerConnectionKind,
    PeerConnectionObserver, SessionDescription, StatsOf, TrackId, TransceiverId,
};

/// The speakers' timing in these checks: the app's wake and limits, with a playout kept awake
/// for a second after the last sound rather than ten, so a check of its end is short.
const SPEAKER: Speaker = Speaker {
    wake: Duration::from_millis(150),
    keep_awake: Duration::from_secs(1),
    start_limit: Duration::from_secs(2),
    end_grace: Duration::from_secs(1),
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

/// Every level told, one a window (a hundredth of a second of what is played, a tenth of the
/// cues), from the last time the list was emptied.
fn levels() -> (Arc<Mutex<Vec<f64>>>, PlayedLevel) {
    let told = Arc::new(Mutex::new(Vec::new()));
    let kept = told.clone();
    (told, Arc::new(move |rms| kept.lock().unwrap().push(rms)))
}

fn mean(levels: &[f64]) -> f64 {
    levels.iter().sum::<f64>() / levels.len().max(1) as f64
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

/// Two connected connections, `a` sending `track` as `kind` and `b` receiving it on `section`.
struct Linked {
    a: Arc<dyn PeerConnection>,
    b: Arc<dyn PeerConnection>,
    heard_a: Arc<Heard>,
    heard_b: Arc<Heard>,
    section: TransceiverId,
}

impl Linked {
    async fn new(sender: &WebRtc, receiver: &WebRtc, kind: MediaKind, track: TrackId) -> Self {
        Self::offering(sender, receiver, kind, track, |offer| offer).await
    }

    /// Linked by `sender`'s offer as `rewritten` leaves it, in place of the offer itself.
    async fn offering(
        sender: &WebRtc,
        receiver: &WebRtc,
        kind: MediaKind,
        track: TrackId,
        rewritten: impl Fn(String) -> String,
    ) -> Self {
        let (heard_a, heard_b) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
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
        a.add_transceiver(
            kind,
            Some(track),
            Direction::SendOnly,
            Some("sent".into()),
            Vec::new(),
        )
        .await
        .expect("a sending transceiver");
        let offer = rewritten(a.create_offer(false).await.expect("an offer"));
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
        Self {
            a,
            b,
            heard_a,
            heard_b,
            section,
        }
    }

    /// Trades candidates until `done`, failing after 15 s with `what`.
    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        let started = Instant::now();
        let (mut sent_a, mut sent_b) = (0, 0);
        loop {
            let from_a: Vec<IceCandidate> =
                self.heard_a.candidates.lock().unwrap()[sent_a..].to_vec();
            let from_b: Vec<IceCandidate> =
                self.heard_b.candidates.lock().unwrap()[sent_b..].to_vec();
            sent_a += from_a.len();
            sent_b += from_b.len();
            for candidate in from_a {
                self.b
                    .add_ice_candidate(candidate)
                    .await
                    .expect("b takes a's candidate");
            }
            for candidate in from_b {
                self.a
                    .add_ice_candidate(candidate)
                    .await
                    .expect("a takes b's candidate");
            }
            // Read before the assertion, whose panic would otherwise poison the lock the
            // connection's own thread takes next, aborting the run before it reports.
            let state = *self.heard_b.state.lock().unwrap();
            if state == Some(ConnectionState::Connected) && done() {
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "{what} within 15 s: state {state:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn close(&self) {
        self.a.close();
        self.b.close();
        assert_eq!(self.a.connection_state(), ConnectionState::Closed);
    }
}

fn tone(hz: f64, played: PlayedLevel) -> Arc<WebRtc> {
    WebRtc::new(
        Audio::Tone {
            hz,
            played,
            cues: Arc::new(|_| {}),
        },
        SPEAKER,
        VideoCodecs::All(H264Library::default()),
    )
    .expect("WebRTC starts")
}

#[test]
fn a_tone_sent_is_played_on_the_other_side() {
    let (_, sender_played) = level();
    let (heard_level, receiver_played) = level();
    let sender = tone(440.0, sender_played);
    let receiver = tone(0.0, receiver_played);
    block_on(async {
        let microphone = sender.open_microphone().expect("a microphone track");
        assert!(
            !sender.recording(),
            "the microphone was opened for a track not sent"
        );
        let linked = Linked::new(&sender, &receiver, MediaKind::Audio, microphone).await;
        assert!(
            linked.b.receiver_track(linked.section).is_some(),
            "the section has a track"
        );
        linked
            .until("the tone was played", || {
                *heard_level.lock().unwrap() > 0.05
            })
            .await;
        assert!(sender.recording(), "the microphone sent is not open");
        assert!(
            !receiver.recording(),
            "the side that sends nothing opened its microphone"
        );
        let stats = linked
            .b
            .stats(StatsOf::Connection)
            .await
            .expect("statistics");
        assert!(
            stats.contains("\"inbound-rtp\""),
            "the receiver counts what it received"
        );
        linked.close();
    });
}

#[test]
fn the_input_volume_scales_what_is_sent() {
    let (_, sender_played) = level();
    let (heard_level, receiver_played) = level();
    let sender = tone(440.0, sender_played);
    let receiver = tone(0.0, receiver_played);
    // The tone is a quarter of full scale, whose root mean square is about 0.18 as sent.
    sender.set_input_volume(0.25);
    block_on(async {
        let microphone = sender.open_microphone().expect("a microphone track");
        let linked = Linked::new(&sender, &receiver, MediaKind::Audio, microphone).await;
        linked
            .until("the quieter tone was played", || {
                *heard_level.lock().unwrap() > 0.02
            })
            .await;
        // Long enough for the level to settle where it will stay.
        std::thread::sleep(Duration::from_secs(1));
        let loudest = *heard_level.lock().unwrap();
        assert!(
            loudest < 0.09,
            "the tone played at {loudest}, louder than a quarter of its volume"
        );
        linked.close();
    });
}

/// What a watch saw: how many frames, and of the last, its size and whether its picture's left
/// side was darker than its right (the pattern's ramp rises to the right).
#[derive(Default)]
struct Seen {
    frames: usize,
    size: (u32, u32),
    rising: usize,
}

fn seeing() -> (Arc<Mutex<Seen>>, aspen_client_webrtc::FrameSink) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let kept = seen.clone();
    (
        seen,
        Box::new(move |frame: VideoFrame<'_>| {
            let (width, height) = (frame.width as usize, frame.height as usize);
            assert_eq!(frame.bgra.len(), width * height * 4);
            let row = height / 2;
            let blue = |x: usize| frame.bgra[(row * width + x) * 4];
            let mut seen = kept.lock().unwrap();
            seen.frames += 1;
            seen.size = (frame.width, frame.height);
            // The bar is 16 pixels wide, so it covers at most one of these in a frame.
            if blue(width / 4) < blue(width * 3 / 4) {
                seen.rising += 1;
            }
        }),
    )
}

#[test]
fn a_picture_sent_is_drawn_on_the_other_side() {
    let (_, played) = level();
    let sender = tone(0.0, played.clone());
    let receiver = tone(0.0, played);
    block_on(async {
        let camera = sender
            .open_camera(&CameraChoice::Pattern)
            .expect("a pattern track");
        let (preview, preview_sink) = seeing();
        let _preview = sender
            .watch(&camera, false, None, preview_sink)
            .expect("the sent track is watched");
        let linked = Linked::new(&sender, &receiver, MediaKind::Video, camera).await;
        let received = linked
            .b
            .receiver_track(linked.section)
            .expect("the section has a track");
        let (seen, sink) = seeing();
        let watch = receiver
            .watch(&received, false, None, sink)
            .expect("the received track is watched");
        linked
            .until("30 frames were drawn", || seen.lock().unwrap().frames >= 30)
            .await;
        {
            let seen = seen.lock().unwrap();
            let (width, height) = seen.size;
            assert!(
                width > 0 && width * 9 == height * 16,
                "a frame of the camera's shape arrived, {width}x{height}"
            );
            assert!(
                seen.rising * 10 >= seen.frames * 8,
                "the picture arrived the right way round: {} of {} rising",
                seen.rising,
                seen.frames
            );
        }
        assert!(preview.lock().unwrap().frames >= 30, "the preview is drawn");
        let stats = linked
            .b
            .stats(StatsOf::Connection)
            .await
            .expect("statistics");
        let decoded = frames_decoded(&stats);
        assert!(decoded >= 30, "the receiver decoded {decoded} frames");
        drop(watch);
        let after = seen.lock().unwrap().frames;
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            seen.lock().unwrap().frames,
            after,
            "no frame reaches a watch that was dropped"
        );
        linked.close();
    });
}

#[test]
fn a_preview_of_oneself_is_mirrored() {
    let (_, played) = level();
    let webrtc = tone(0.0, played);
    let camera = webrtc
        .open_camera(&CameraChoice::Pattern)
        .expect("a pattern track");
    let (mirrored, sink) = seeing();
    let _watch = webrtc
        .watch(&camera, true, None, sink)
        .expect("the track is watched");
    let started = Instant::now();
    while mirrored.lock().unwrap().frames < 10 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the pattern made no frames"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let seen = mirrored.lock().unwrap();
    assert!(
        seen.rising * 10 <= seen.frames * 2,
        "a mirrored ramp falls to the right: {} of {} rising",
        seen.rising,
        seen.frames
    );
}

/// The frames the statistics report says a video receiver decoded.
fn frames_decoded(stats: &str) -> u64 {
    let report: serde_json::Value = serde_json::from_str(stats).expect("statistics are JSON");
    let entries: Vec<&serde_json::Value> = match &report {
        serde_json::Value::Array(entries) => entries.iter().collect(),
        serde_json::Value::Object(entries) => entries.values().collect(),
        _ => Vec::new(),
    };
    entries
        .into_iter()
        .filter(|entry| entry["type"] == "inbound-rtp" && entry["kind"] == "video")
        .filter_map(|entry| entry["framesDecoded"].as_u64())
        .sum()
}

/// `sdp` with its video section's formats cut to those of `codec` and their retransmissions.
/// SDP is a field a line (RFC 8866, section 5); a section's formats are listed by its `m=` line
/// and described by its `a=rtpmap`, `a=fmtp`, and `a=rtcp-fb` lines, each led by the format's
/// number, and a retransmission's `a=fmtp` names the format it carries (`apt`, RFC 4588).
#[cfg(target_os = "macos")]
fn offering_only(sdp: &str, codec: &str) -> String {
    let lines: Vec<&str> = sdp.split("\r\n").collect();
    let mut in_video = false;
    let mut named = Vec::new();
    let mut carries = Vec::new();
    for line in &lines {
        if let Some(media) = line.strip_prefix("m=") {
            in_video = media.split(' ').next() == Some("video");
        } else if in_video && let Some(rest) = line.strip_prefix("a=rtpmap:") {
            let (format, encoding) = rest.split_once(' ').expect("a=rtpmap:<format> <encoding>");
            let name = encoding.split('/').next().expect("<name>/<clock rate>");
            if name.eq_ignore_ascii_case(codec) {
                named.push(format.to_owned());
            }
        } else if in_video && let Some(rest) = line.strip_prefix("a=fmtp:") {
            let (format, parameters) = rest.split_once(' ').expect("a=fmtp:<format> <parameters>");
            for parameter in parameters.split(';') {
                if let Some(("apt", carried)) = parameter.trim().split_once('=') {
                    carries.push((format.to_owned(), carried.to_owned()));
                }
            }
        }
    }
    assert!(!named.is_empty(), "the offer has no {codec}:\n{sdp}");
    let mut kept: Vec<String> = carries
        .into_iter()
        .filter(|(_, carried)| named.contains(carried))
        .map(|(format, _)| format)
        .collect();
    kept.extend(named);
    let leading = |line: &str, prefix: &str| {
        line.strip_prefix(prefix)
            .and_then(|rest| rest.split([' ', ':']).next())
            .map(str::to_owned)
    };
    let mut out = Vec::new();
    in_video = false;
    for line in lines {
        if let Some(media) = line.strip_prefix("m=") {
            let fields: Vec<&str> = media.split(' ').collect();
            in_video = fields[0] == "video";
            if in_video {
                let formats = fields[3..]
                    .iter()
                    .filter(|format| kept.iter().any(|k| k == *format));
                let fields: Vec<&str> = fields[..3]
                    .iter()
                    .copied()
                    .chain(formats.copied())
                    .collect();
                out.push(format!("m={}", fields.join(" ")));
                continue;
            }
        } else if in_video {
            let format = ["a=rtpmap:", "a=fmtp:", "a=rtcp-fb:"]
                .into_iter()
                .find_map(|prefix| leading(line, prefix));
            // `a=rtcp-fb:*` applies to every format.
            if format.is_some_and(|format| format != "*" && !kept.contains(&format)) {
                continue;
            }
        }
        out.push(line.to_owned());
    }
    out.join("\r\n")
}

/// The first video RTP entry of `kind` (`outbound-rtp`, `inbound-rtp`) in a statistics report.
fn video_rtp(stats: &str, kind: &str) -> serde_json::Value {
    let report: serde_json::Value = serde_json::from_str(stats).expect("statistics are JSON");
    let entries: Vec<serde_json::Value> = match report {
        serde_json::Value::Array(entries) => entries,
        serde_json::Value::Object(entries) => entries.into_iter().map(|(_, entry)| entry).collect(),
        _ => Vec::new(),
    };
    entries
        .into_iter()
        .find(|entry| entry["type"] == kind && entry["kind"] == "video")
        .unwrap_or_else(|| panic!("no video {kind} in {stats}"))
}

/// H.264 on macOS is VideoToolbox's, through the SDK's factories beside the library's own, which
/// have no H.264 (`aspen_platform::VideoEncoders`): a call offering H.264 alone is encoded and
/// decoded by it.
#[cfg(target_os = "macos")]
#[test]
fn h264_is_encoded_and_decoded_by_video_toolbox() {
    let (_, played) = level();
    let sender = tone(0.0, played.clone());
    let receiver = tone(0.0, played);
    block_on(async {
        let camera = sender
            .open_camera(&CameraChoice::Pattern)
            .expect("a pattern track");
        let linked = Linked::offering(&sender, &receiver, MediaKind::Video, camera, |offer| {
            offering_only(&offer, "H264")
        })
        .await;
        let received = linked
            .b
            .receiver_track(linked.section)
            .expect("the section has a track");
        let (seen, sink) = seeing();
        let _watch = receiver
            .watch(&received, false, None, sink)
            .expect("the received track is watched");
        linked
            .until("30 frames were drawn", || seen.lock().unwrap().frames >= 30)
            .await;
        {
            let seen = seen.lock().unwrap();
            assert!(
                seen.rising * 10 >= seen.frames * 8,
                "the picture arrived the right way round: {} of {} rising",
                seen.rising,
                seen.frames
            );
        }
        let sent = video_rtp(
            &linked
                .a
                .stats(StatsOf::Connection)
                .await
                .expect("statistics"),
            "outbound-rtp",
        );
        assert_eq!(sent["encoderImplementation"], "VideoToolbox", "{sent}");
        let got = video_rtp(
            &linked
                .b
                .stats(StatsOf::Connection)
                .await
                .expect("statistics"),
            "inbound-rtp",
        );
        assert_eq!(got["decoderImplementation"], "VideoToolbox", "{got}");
        linked.close();
    });
}

/// A tone factory offering `video`.
#[cfg(target_os = "linux")]
fn tone_with(video: VideoCodecs) -> Arc<WebRtc> {
    WebRtc::new(
        Audio::Tone {
            hz: 0.0,
            played: Arc::new(|_| {}),
            cues: Arc::new(|_| {}),
        },
        SPEAKER,
        video,
    )
    .expect("WebRTC starts")
}

/// The `profile-level-id` of each H.264 format the video section of `sdp` offers.
#[cfg(target_os = "linux")]
fn h264_offered(sdp: &str) -> Vec<String> {
    let mut in_video = false;
    let mut formats = Vec::new();
    for line in sdp.split("\r\n") {
        if let Some(media) = line.strip_prefix("m=") {
            in_video = media.split(' ').next() == Some("video");
        } else if in_video && let Some(rest) = line.strip_prefix("a=rtpmap:") {
            let (format, encoding) = rest.split_once(' ').expect("a=rtpmap:<format> <encoding>");
            if encoding.split('/').next() == Some("H264") {
                formats.push(format.to_owned());
            }
        }
    }
    formats
        .iter()
        .map(|format| {
            let prefix = format!("a=fmtp:{format} ");
            let parameters = sdp
                .split("\r\n")
                .find_map(|line| line.strip_prefix(prefix.as_str()))
                .expect("each H.264 format has its parameters");
            parameters
                .split(';')
                .find_map(|parameter| parameter.trim().strip_prefix("profile-level-id="))
                .expect("each H.264 format names its profile and level")
                .to_owned()
        })
        .collect()
}

/// Linux offers H.264 while the factory's library holds one, and not otherwise: connections the
/// same factory makes as its library is found and removed again offer it and stop offering it,
/// at constrained baseline and baseline at level 5.2. WebRTC reads a connection's codecs as it
/// makes it.
#[cfg(target_os = "linux")]
#[test]
fn h264_is_offered_while_a_library_is_there_and_not_otherwise() {
    use aspen_client_media::openh264::{Found, Origin, Version};
    let library = H264Library::default();
    let factory = tone_with(VideoCodecs::All(library.clone()));
    let camera = factory
        .open_camera(&CameraChoice::Pattern)
        .expect("a pattern track");
    let offered = || {
        block_on(async {
            let connection = factory
                .create(
                    PeerConnectionKind::Call,
                    Configuration::default(),
                    Arc::new(Heard::default()),
                )
                .await
                .expect("a connection");
            connection
                .add_transceiver(
                    MediaKind::Video,
                    Some(camera.clone()),
                    Direction::SendOnly,
                    Some("sent".into()),
                    Vec::new(),
                )
                .await
                .expect("a sending transceiver");
            let offer = connection.create_offer(false).await.expect("an offer");
            connection.close();
            h264_offered(&offer)
        })
    };
    assert_eq!(offered(), Vec::<String>::new());
    // Only whether one is there decides the offer; nothing is loaded until a codec is made.
    library.set(Some(Found {
        path: "/nonexistent/libopenh264.so".into(),
        origin: Origin::Cisco,
        version: Version {
            major: 2,
            minor: 7,
            revision: 0,
        },
    }));
    assert_eq!(offered(), ["42e034", "420034"]);
    library.set(None);
    assert_eq!(offered(), Vec::<String>::new());
}

/// H.264 on Linux is OpenH264's, through the library the factory holds: a sender offering H.264
/// alone sends it, encoded by OpenH264, and a receiver offering every codec decodes it by OpenH264
/// and draws it the right way round. Needs Cisco's library, where `ASPEN_OPENH264` names it.
#[cfg(target_os = "linux")]
#[test]
fn h264_is_encoded_and_decoded_by_openh264() {
    use aspen_client_media::openh264::{Found, Origin, check};
    let Some(path) = std::env::var_os("ASPEN_OPENH264").map(std::path::PathBuf::from) else {
        eprintln!("ASPEN_OPENH264 names no OpenH264 library, so calls' H.264 is not checked");
        return;
    };
    let version = check(&path, Origin::Cisco).expect("Cisco's library");
    let library = H264Library::new(Some(Found {
        path,
        origin: Origin::Cisco,
        version,
    }));
    let sender = tone_with(VideoCodecs::H264Alone(library.clone()));
    let receiver = tone_with(VideoCodecs::All(library));
    block_on(async {
        let camera = sender
            .open_camera(&CameraChoice::Pattern)
            .expect("a pattern track");
        let linked = Linked::new(&sender, &receiver, MediaKind::Video, camera).await;
        let received = linked
            .b
            .receiver_track(linked.section)
            .expect("the section has a track");
        let (seen, sink) = seeing();
        let _watch = receiver
            .watch(&received, false, None, sink)
            .expect("the received track is watched");
        linked
            .until("30 frames were drawn", || seen.lock().unwrap().frames >= 30)
            .await;
        {
            let seen = seen.lock().unwrap();
            assert!(
                seen.rising * 10 >= seen.frames * 8,
                "the picture arrived the right way round: {} of {} rising",
                seen.rising,
                seen.frames
            );
        }
        let sent = video_rtp(
            &linked
                .a
                .stats(StatsOf::Connection)
                .await
                .expect("statistics"),
            "outbound-rtp",
        );
        assert_eq!(sent["encoderImplementation"], "OpenH264", "{sent}");
        let got = video_rtp(
            &linked
                .b
                .stats(StatsOf::Connection)
                .await
                .expect("statistics"),
            "inbound-rtp",
        );
        assert_eq!(got["decoderImplementation"], "OpenH264", "{got}");
        linked.close();
    });
}

#[test]
fn a_camera_asked_of_a_machine_without_one_is_none() {
    let (_, played) = level();
    let webrtc = tone(0.0, played);
    // A machine with a camera would open it, so this asserts only where the system lists none.
    if webrtc.cameras().is_empty() {
        for choice in [None, Some("no such camera".to_string())] {
            assert_eq!(
                webrtc.open_camera(&CameraChoice::Device(choice)),
                Err(CameraError::NoCamera)
            );
        }
    }
}

#[test]
fn a_shared_screen_is_drawn_on_the_other_side_and_lets_go_of_its_listener() {
    let (_, played) = level();
    let sender = tone(0.0, played.clone());
    let receiver = tone(0.0, played);
    let told = Arc::new(Mutex::new(Vec::new()));
    let kept = told.clone();
    let screen = sender
        .open_screen(
            ScreenChoice::Pattern,
            ScreenContent::Detail,
            Box::new(move |state| kept.lock().unwrap().push(state)),
        )
        .expect("a screen track");
    assert_eq!(*told.lock().unwrap(), vec![ShareState::Started]);
    block_on(async {
        let linked = Linked::new(&sender, &receiver, MediaKind::Video, screen.clone()).await;
        let received = linked
            .b
            .receiver_track(linked.section)
            .expect("the section has a track");
        let (seen, sink) = seeing();
        let _watch = receiver
            .watch(&received, false, None, sink)
            .expect("the received track is watched");
        linked
            .until("30 frames of the screen were drawn", || {
                seen.lock().unwrap().frames >= 30
            })
            .await;
        // A screen watched with no bound arrives whole, as it was shared, so its text reads.
        linked
            .until("the screen arrived at the size it was shared", || {
                seen.lock().unwrap().size == (1920, 1080)
            })
            .await;
        linked.close();
    });
    sender.close_track(&screen);
    let started = Instant::now();
    // The listener goes with the source, once nothing holds the track.
    while Arc::strong_count(&told) > 1 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the share's listener was kept after its track was let go"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(*told.lock().unwrap(), vec![ShareState::Started]);
}

/// The `contentType` of the video a connection sends, as its statistics say: `screenshare` for a
/// screencast, absent for video that moves.
fn sent_content_type(stats: &str) -> Option<String> {
    let report: serde_json::Value = serde_json::from_str(stats).expect("statistics are JSON");
    let entries: Vec<&serde_json::Value> = match &report {
        serde_json::Value::Array(entries) => entries.iter().collect(),
        serde_json::Value::Object(entries) => entries.values().collect(),
        _ => Vec::new(),
    };
    let sent = entries
        .into_iter()
        .find(|entry| entry["type"] == "outbound-rtp" && entry["kind"] == "video")
        .expect("the video sent");
    sent["contentType"].as_str().map(str::to_owned)
}

#[test]
fn a_screen_shared_as_motion_is_encoded_as_video_and_a_screencast_as_one() {
    let (_, played) = level();
    let sender = tone(0.0, played.clone());
    let receiver = tone(0.0, played);
    for (content, expected) in [
        (ScreenContent::Detail, Some("screenshare")),
        (ScreenContent::Motion, None),
    ] {
        let screen = sender
            .open_screen(ScreenChoice::Pattern, content, Box::new(|_| {}))
            .expect("a screen track");
        block_on(async {
            let linked = Linked::new(&sender, &receiver, MediaKind::Video, screen.clone()).await;
            let received = linked
                .b
                .receiver_track(linked.section)
                .expect("the section has a track");
            let (seen, sink) = seeing();
            let _watch = receiver
                .watch(&received, false, None, sink)
                .expect("the received track is watched");
            linked
                .until("frames of the screen were drawn", || {
                    seen.lock().unwrap().frames >= 10
                })
                .await;
            let stats = linked
                .a
                .stats(StatsOf::Connection)
                .await
                .expect("statistics");
            assert_eq!(
                sent_content_type(&stats).as_deref(),
                expected,
                "{content:?}"
            );
            linked.close();
        });
        sender.close_track(&screen);
    }
}

#[test]
fn a_watch_with_a_bound_gets_frames_within_it_of_the_same_shape() {
    let (_, played) = level();
    let webrtc = tone(0.0, played);
    let camera = webrtc
        .open_camera(&CameraChoice::Pattern)
        .expect("a pattern track");
    let (seen, sink) = seeing();
    let _watch = webrtc
        .watch(&camera, false, Some((400, 400)), sink)
        .expect("the track is watched");
    let started = Instant::now();
    while seen.lock().unwrap().frames < 3 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the pattern made no frames"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // 1920 by 1080 fitted within 400 by 400, to even sizes.
    assert_eq!(seen.lock().unwrap().size, (400, 224));
}

#[test]
fn a_cue_is_played_without_a_call_and_its_playout_ends() {
    let (_, played) = level();
    let (heard_level, cues) = level();
    let factory = WebRtc::new(
        Audio::Tone {
            hz: 0.0,
            played,
            cues,
        },
        SPEAKER,
        VideoCodecs::All(H264Library::default()),
    )
    .expect("WebRTC starts");
    // Half a second of 1 kHz at a quarter of full scale, whose root mean square is about 0.18.
    let cue: Vec<i16> = (0..24_000)
        .map(|at| {
            (8192.0 * (2.0 * std::f64::consts::PI * 1000.0 * f64::from(at) / 48_000.0).sin()) as i16
        })
        .collect();
    assert!(
        factory.play(0, &cue, false).is_some(),
        "the cue was refused"
    );
    let started = Instant::now();
    while *heard_level.lock().unwrap() < 0.1 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the cue was not played"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // Past its end, nothing more plays.
    std::thread::sleep(Duration::from_millis(1500));
    *heard_level.lock().unwrap() = 0.0;
    std::thread::sleep(Duration::from_millis(500));
    let after = *heard_level.lock().unwrap();
    assert!(after < 0.01, "{after} played after the cue ended");
}

/// A cue given to a device that has taken no output waits for it to wake, and the playout kept
/// for it runs on in silence for the speaker's `keep_awake` after it ends, then stops.
#[test]
fn a_cue_waits_for_the_device_to_wake_and_its_playout_stays_awake() {
    let (_, played) = level();
    let (told, cues) = levels();
    let factory = WebRtc::new(
        Audio::Tone {
            hz: 0.0,
            played,
            cues,
        },
        Speaker {
            wake: Duration::from_millis(500),
            ..SPEAKER
        },
        VideoCodecs::All(H264Library::default()),
    )
    .expect("WebRTC starts");
    // Three tenths of a second: it ends at eight tenths, once the device has woken.
    factory
        .play(0, &cue(440.0, 0.3), false)
        .expect("the cue is played");
    std::thread::sleep(Duration::from_millis(1500));
    let heard = std::mem::take(&mut *told.lock().unwrap());
    let first = heard
        .iter()
        .position(|level| *level > 0.1)
        .unwrap_or_else(|| panic!("the cue was not played: {heard:?}"));
    assert!(
        first >= 4,
        "the cue was heard {first} tenths in, before the device woke: {heard:?}"
    );
    // Its playout stays awake for a second past its end, until about two seconds in, then stops.
    std::thread::sleep(Duration::from_millis(3000));
    let awake = std::mem::take(&mut *told.lock().unwrap());
    assert!(
        !awake.is_empty() && awake.iter().all(|level| *level < 0.01),
        "the playout was not kept awake in silence: {awake:?}"
    );
    std::thread::sleep(Duration::from_millis(1000));
    let asleep = told.lock().unwrap().len();
    assert_eq!(asleep, 0, "the playout ran on past its keep-awake");
}

/// At most two of one sound play at once, a looped one among them, as the TypeScript client's
/// `MAX_PLAYING_PER_SOUND` allows; another sound still plays, and a looped sound plays until it
/// is stopped.
#[test]
fn two_of_one_sound_play_at_once_and_a_loop_until_stopped() {
    let (_, played) = level();
    let (heard_level, cues) = level();
    let factory = WebRtc::new(
        Audio::Tone {
            hz: 0.0,
            played,
            cues,
        },
        SPEAKER,
        VideoCodecs::All(H264Library::default()),
    )
    .expect("WebRTC starts");
    let ring = cue(440.0, 0.5);
    let looped = factory.play(0, &ring, true).expect("the first is played");
    assert!(
        factory.play(0, &ring, false).is_some(),
        "the second is played"
    );
    assert!(factory.play(0, &ring, false).is_none(), "a third is played");
    assert!(
        factory.play(1, &ring, false).is_some(),
        "another sound is refused"
    );
    // Well past the half second each lasts, the loop still plays.
    std::thread::sleep(Duration::from_millis(1500));
    *heard_level.lock().unwrap() = 0.0;
    std::thread::sleep(Duration::from_millis(500));
    let looping = *heard_level.lock().unwrap();
    assert!(
        looping > 0.1,
        "the loop played at {looping} after its first turn"
    );
    assert!(
        factory.play(0, &ring, false).is_some(),
        "the second ended but stayed counted"
    );
    factory.stop_playing(looped);
    std::thread::sleep(Duration::from_millis(1500));
    *heard_level.lock().unwrap() = 0.0;
    std::thread::sleep(Duration::from_millis(500));
    let after = *heard_level.lock().unwrap();
    assert!(after < 0.01, "{after} played after the loop was stopped");
}

/// A tone of `hz` at half of full scale lasting `seconds`.
fn cue(hz: f64, seconds: f64) -> Vec<i16> {
    let samples = (48_000.0 * seconds) as usize;
    (0..samples)
        .map(|i| (16_384.0 * (2.0 * std::f64::consts::PI * hz * i as f64 / 48_000.0).sin()) as i16)
        .collect()
}

/// A second of noise at a quarter of full scale, whose root mean square is about 0.14: a sound
/// with every frequency in it, as the call's sounds have, which a canceller that had only learnt
/// one tone's echo would not take out.
fn noise() -> Vec<i16> {
    let mut state = 0x2545_f491_u32;
    (0..48_000)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 16) as i16) / 4
        })
        .collect()
}

/// The microphone of one side, in the same room as its speakers, hears both the call it plays
/// and the call's sounds: the echo canceller must take each out of what that side sends, so the
/// other side hears neither its own voice back nor this side's sounds.
#[test]
fn what_one_side_plays_is_not_sent_to_the_other() {
    let (sent_back, other_played) = levels();
    let (played_here, here_played) = level();
    let (cues_here, here_cues) = levels();
    let here = WebRtc::new(
        Audio::Room {
            hz: 0.0,
            played: here_played,
            cues: here_cues,
        },
        SPEAKER,
        VideoCodecs::All(H264Library::default()),
    )
    .expect("WebRTC starts");
    let other = tone(440.0, other_played);
    block_on(async {
        let microphone = here.open_microphone().expect("a microphone track");
        let theirs = other.open_microphone().expect("a microphone track");
        let sending = Linked::new(&here, &other, MediaKind::Audio, microphone).await;
        let hearing = Linked::new(&other, &here, MediaKind::Audio, theirs).await;
        hearing
            .until("the other's tone was played here", || {
                *played_here.lock().unwrap() > 0.05
            })
            .await;
        sending
            .until("this side's sound reaches the other", || true)
            .await;
        let sound = here.play(0, &noise(), true).expect("the sound is played");
        // Long enough for the canceller to have learnt the room; then two seconds are
        // averaged, since what a canceller leaves comes and goes window by window.
        std::thread::sleep(Duration::from_secs(5));
        sent_back.lock().unwrap().clear();
        cues_here.lock().unwrap().clear();
        std::thread::sleep(Duration::from_secs(2));
        let reached = mean(&sent_back.lock().unwrap());
        let played = mean(&cues_here.lock().unwrap());
        here.stop_playing(sound);
        std::thread::sleep(Duration::from_millis(500));
        sent_back.lock().unwrap().clear();
        std::thread::sleep(Duration::from_secs(1));
        let voice = sent_back
            .lock()
            .unwrap()
            .iter()
            .copied()
            .fold(0.0, f64::max);
        println!(
            "the sound played at {played:.4} and reached the other at {reached:.4} on average; \
             the other's voice came back at {voice:.4} at most"
        );
        assert!(played > 0.1, "the sound played at {played:.4}");
        assert!(
            reached < played / 10.0,
            "the sound played at {played:.4} reached the other at {reached:.4} on average"
        );
        assert!(voice < 0.02, "the other's voice came back at {voice:.4}");
        sending.close();
        hearing.close();
    });
}

/// A sound played as the call is left, the microphone closed and every connection with it,
/// plays to its end: the playout the call ran stays up for the cue (`CallAdm::StopPlayout`),
/// and nothing that stops the microphone stops it.
#[test]
fn a_sound_played_as_the_call_is_left_plays_whole() {
    let (_, here_played) = level();
    let (cues_here, here_cues) = levels();
    let (heard_there, there_played) = level();
    let here = WebRtc::new(
        Audio::Tone {
            hz: 440.0,
            played: here_played,
            cues: here_cues,
        },
        SPEAKER,
        VideoCodecs::All(H264Library::default()),
    )
    .expect("WebRTC starts");
    let there = tone(660.0, there_played);
    block_on(async {
        let microphone = here.open_microphone().expect("a microphone track");
        let theirs = there.open_microphone().expect("a microphone track");
        let sending = Linked::new(&here, &there, MediaKind::Audio, microphone.clone()).await;
        let hearing = Linked::new(&there, &here, MediaKind::Audio, theirs).await;
        sending
            .until("this side's microphone reaches the other", || {
                *heard_there.lock().unwrap() > 0.05
            })
            .await;
        hearing.until("the other side is heard here", || true).await;
        assert!(here.recording(), "the microphone sent is not open");
        // Six tenths of a second, at half of full scale: its root mean square is about 0.35.
        here.play(0, &cue(880.0, 0.6), false)
            .expect("the sound is played");
        cues_here.lock().unwrap().clear();
        here.close_track(&microphone);
        sending.close();
        hearing.close();
    });
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        !here.recording(),
        "the microphone stayed open after the call was left"
    );
    let heard = cues_here.lock().unwrap().clone();
    let sounding = heard.iter().filter(|level| **level > 0.1).count();
    assert!(
        sounding >= 5,
        "the sound played for {sounding} tenths of its six: {heard:?}"
    );
}
