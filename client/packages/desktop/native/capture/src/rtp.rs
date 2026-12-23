//! The capture connection: a WebRTC peer (str0m) of the voice server's own, holding the
//! connection the server offers for what this helper sends, and the senders that hand it encoded
//! frames (H.264 NAL units or Opus packets, one sender per stream).
//!
//! The renderer passes the server's offers through the shell (`connect` for the first,
//! `renegotiate` for each after, an ICE restart among them) and the answers back; the helper
//! then reaches the server itself, by ICE and DTLS over UDP from one socket on the interface its
//! route to the server takes. str0m packetizes the frames, answers NACKs from what it sent,
//! writes the sender reports, and estimates the bandwidth from the server's transport-wide
//! feedback; that estimate becomes the video encoder's bitrate, within the limits the capture
//! was started with. Keyframe requests are counted and otherwise left to the short keyframe
//! interval, since libobs has no way to force a keyframe on demand.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use str0m::bwe::{Bitrate, BweKind};
use str0m::change::SdpOffer;
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};

/// What a sender carries, which decides its codec, its section, and its clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    /// H.264 in Annex B NAL units, a 90 kHz clock.
    Video,
    /// Opus frames, a 48 kHz clock.
    Audio,
}

impl StreamKind {
    fn clock_rate(self) -> Frequency {
        match self {
            StreamKind::Video => Frequency::NINETY_KHZ,
            StreamKind::Audio => Frequency::FORTY_EIGHT_KHZ,
        }
    }

    fn media_kind(self) -> MediaKind {
        match self {
            StreamKind::Video => MediaKind::Video,
            StreamKind::Audio => MediaKind::Audio,
        }
    }

    fn codec(self) -> Codec {
        match self {
            StreamKind::Video => Codec::H264,
            StreamKind::Audio => Codec::Opus,
        }
    }
}

impl std::fmt::Display for StreamKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            StreamKind::Video => "video",
            StreamKind::Audio => "audio",
        })
    }
}

/// A change the bandwidth estimate asks for, applied by the capture on its own thread.
pub trait Feedback: Send + Sync {
    fn set_bitrate_kbps(&self, kbps: u32);
}

/// What the estimate starts at, before the server's feedback says more: a share's picture is
/// sharp from its first seconds, and the estimate comes down within a second where it must.
const INITIAL_BITRATE_KBPS: u64 = 6_000;
/// The share of the estimate the picture is encoded at. The rest carries the sound, the RTP and
/// SRTP headers, retransmissions, and the estimate's own error: an encoder at the whole estimate
/// sends more than the path carries, and what does not fit waits in the path's buffers, so the
/// picture arrives later and later.
const VIDEO_SHARE_OF_ESTIMATE: f64 = 0.8;
/// How often at most the encoder bitrate follows the estimate, but for a sharp fall.
const BITRATE_UPDATE_INTERVAL: Duration = Duration::from_millis(1500);
/// A target below this share of the bitrate set is followed at once: every moment the picture
/// is encoded above what the path carries adds to its delay.
const SHARP_FALL: f64 = 0.9;
/// How often str0m reports the path's statistics, which the capture's report reads.
const STATS_INTERVAL: Duration = Duration::from_secs(1);
/// How often each stream's sender report goes out: the picture's every second by str0m's own
/// default, and the sound's as often rather than str0m's five seconds. A receiver cannot place
/// the sound against the picture until both have reported, and until then the voice server has
/// no capture time for the sound to forward, so a share's first seconds play out of sync.
const SENDER_REPORT_INTERVAL: Duration = Duration::from_secs(1);
/// The longest the network thread waits for a packet before str0m's timers are run again. It
/// otherwise waits until str0m's next timer (`State::next`), its pacer's among them; a frame
/// written meanwhile on the capture's thread may bring that sooner, which the network thread
/// sees only once it wakes, so this bounds how late the pacer's packets can go out.
const MAX_WAIT: Duration = Duration::from_millis(10);
/// The shortest wait a read timeout is given: a zero timeout means none on every platform.
const MIN_WAIT: Duration = Duration::from_millis(1);
/// The most due timers one drain runs before handing the thread back: enough for any burst of
/// packets str0m's pacer has fallen behind on, and a bound should a timer never stop being due.
const MAX_DUE_TIMERS: u32 = 10_000;
/// Large enough for any datagram str0m or the server sends.
const DATAGRAM: usize = 2048;

/// Whom the estimate steers: the video encoder, within its limits.
struct Steering {
    feedback: Arc<dyn Feedback>,
    min_kbps: u32,
    max_kbps: u32,
    /// When the bitrate was last set, and to what.
    last: Option<Instant>,
    set_kbps: u32,
}

impl Steering {
    /// The picture's bitrate for an estimate of `estimate_kbps`, within the capture's limits.
    fn target_kbps(&self, estimate_kbps: u64) -> u32 {
        let share = (estimate_kbps as f64 * VIDEO_SHARE_OF_ESTIMATE) as u64;
        u32::try_from(share)
            .unwrap_or(u32::MAX)
            .clamp(self.min_kbps, self.max_kbps)
    }

    /// The bitrate to set the encoder to at `now` for an estimate of `estimate_kbps`, noted as
    /// set, or `None` to leave it: a fall past `SHARP_FALL` is followed at once, and any other
    /// change at most every `BITRATE_UPDATE_INTERVAL`, since the estimate wavers and NVENC
    /// answers every change with a keyframe.
    fn follow(&mut self, estimate_kbps: u64, now: Instant) -> Option<u32> {
        let kbps = self.target_kbps(estimate_kbps);
        if kbps == self.set_kbps {
            return None;
        }
        let sharp_fall = f64::from(kbps) < f64::from(self.set_kbps) * SHARP_FALL;
        let too_soon = self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < BITRATE_UPDATE_INTERVAL);
        if too_soon && !sharp_fall {
            return None;
        }
        self.set_kbps = kbps;
        self.last = Some(now);
        Some(kbps)
    }
}

/// What str0m last reported of the path, for the capture's report.
#[derive(Clone, Copy, Default)]
pub struct PathStats {
    pub rtt: Option<Duration>,
    /// The fraction of packets lost on the way to the server over the last second.
    pub loss: Option<f32>,
    /// Every byte sent on the connection, media, retransmissions, and RTCP alike.
    pub sent_bytes: u64,
    /// The NACKs the server sent for the picture.
    pub video_nacks: u64,
}

struct State {
    rtc: Rtc,
    /// The mids of the latest offer's sections, which the senders choose theirs among.
    mids: Vec<Mid>,
    steering: Option<Steering>,
    /// When str0m next needs time, as its last poll said; `None` before the first.
    next: Option<Instant>,
}

/// One capture's connection to the voice server.
pub struct Connection {
    state: Mutex<State>,
    socket: UdpSocket,
    local: SocketAddr,
    stopped: AtomicBool,
    keyframes_wanted: AtomicU64,
    /// The latest bandwidth estimate from the server's feedback, in kbps; 0 before the first.
    estimate_kbps: AtomicU64,
    path: Mutex<PathStats>,
    /// Datagrams the socket would not send.
    failed_sends: AtomicU64,
    /// A presentation time of the capture clock, in microseconds, and the instant it maps to
    /// (`place`), shared by every stream of the capture: each frame is stamped with the instant
    /// its presentation time comes to on that anchor, not the instant it is sent, so the sender
    /// reports of its picture and its sound agree however long the encoders take, and a receiver
    /// synchronizes them.
    epoch: Mutex<Option<(f64, Instant)>>,
}

/// The capture's connection while one runs; one capture runs at a time.
static CURRENT: Mutex<Option<Arc<Connection>>> = Mutex::new(None);

/// The voice server's UDP candidates in an offer, highest priority first as it lists them.
fn udp_candidates(sdp: &str) -> Vec<SocketAddr> {
    sdp.lines()
        .filter_map(|line| line.trim().strip_prefix("a=candidate:"))
        .filter_map(|candidate| Candidate::from_sdp_string(&format!("candidate:{candidate}")).ok())
        .filter(|candidate| candidate.proto() == Protocol::Udp)
        .map(|candidate| candidate.addr())
        .collect()
}

/// The mids of an offer's media sections, in its order.
fn mids(sdp: &str) -> Vec<Mid> {
    sdp.lines()
        .filter_map(|line| line.trim().strip_prefix("a=mid:"))
        .map(Mid::from)
        .collect()
}

/// The address of this machine's interface that the route to `remote` leaves by: what a
/// connected UDP socket is bound to, which sends nothing.
fn route_to(remote: SocketAddr) -> std::io::Result<IpAddr> {
    let unspecified: IpAddr = if remote.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    let probe = UdpSocket::bind((unspecified, 0))?;
    probe.connect(remote)?;
    Ok(probe.local_addr()?.ip())
}

/// Answers the first offer of a capture's connection, ending any connection before it, and
/// starts reaching the server.
pub fn connect(offer: &str) -> Result<String, String> {
    close();
    let parsed = SdpOffer::from_sdp_string(offer).map_err(|e| format!("the offer: {e}"))?;
    let (ip, remote) = udp_candidates(offer)
        .into_iter()
        .find_map(|remote| route_to(remote).ok().map(|ip| (ip, remote)))
        .ok_or("the voice server offered no UDP address this machine can reach")?;
    let socket = UdpSocket::bind((ip, 0)).map_err(|e| format!("UDP socket on {ip}: {e}"))?;
    let local = socket
        .local_addr()
        .map_err(|e| format!("UDP socket: {e}"))?;
    socket
        .set_read_timeout(Some(MAX_WAIT))
        .map_err(|e| format!("UDP socket: {e}"))?;
    // str0m's DTLS and SRTP in Rust alone; installing it again does nothing.
    str0m::crypto::from_feature_flags().install_process_default();
    let mut rtc = Rtc::builder()
        .clear_codecs()
        .enable_h264(true)
        .enable_opus(true, false)
        .enable_bwe(Some(Bitrate::kbps(INITIAL_BITRATE_KBPS)))
        .set_stats_interval(Some(STATS_INTERVAL))
        .set_rtcp_report_interval_audio(SENDER_REPORT_INTERVAL)
        .set_rtcp_report_interval_video(SENDER_REPORT_INTERVAL)
        .build(Instant::now());
    let candidate = Candidate::host(local, "udp").map_err(|e| format!("candidate: {e}"))?;
    rtc.add_local_candidate(candidate);
    let answer = rtc
        .sdp_api()
        .accept_offer(parsed)
        .map_err(|e| format!("the offer cannot be answered: {e}"))?
        .to_sdp_string();
    let connection = Arc::new(Connection {
        state: Mutex::new(State {
            rtc,
            mids: mids(offer),
            steering: None,
            next: None,
        }),
        socket,
        local,
        stopped: AtomicBool::new(false),
        keyframes_wanted: AtomicU64::new(0),
        estimate_kbps: AtomicU64::new(0),
        path: Mutex::new(PathStats::default()),
        failed_sends: AtomicU64::new(0),
        epoch: Mutex::new(None),
    });
    connection.touch();
    let network = Arc::clone(&connection);
    std::thread::Builder::new()
        .name("aspen-rtc".into())
        .spawn(move || network.run())
        .map_err(|e| format!("network thread: {e}"))?;
    eprintln!("aspen-capture: reaching the voice server at {remote} from {local}");
    *CURRENT.lock().expect("connection lock") = Some(connection);
    Ok(answer)
}

/// Answers a later offer of the running capture's connection: a section added or taken away,
/// or an ICE restart.
pub fn renegotiate(offer: &str) -> Result<String, String> {
    let connection = CURRENT
        .lock()
        .expect("connection lock")
        .clone()
        .ok_or("no capture is running")?;
    let parsed = SdpOffer::from_sdp_string(offer).map_err(|e| format!("the offer: {e}"))?;
    let answer = {
        let mut state = connection.state.lock().expect("state lock");
        let answer = state
            .rtc
            .sdp_api()
            .accept_offer(parsed)
            .map_err(|e| format!("the offer cannot be answered: {e}"))?
            .to_sdp_string();
        state.mids = mids(offer);
        answer
    };
    connection.touch();
    Ok(answer)
}

/// Ends the capture's connection, if one runs.
pub fn close() {
    let taken = CURRENT.lock().expect("connection lock").take();
    if let Some(connection) = taken {
        connection.stopped.store(true, Ordering::SeqCst);
        connection
            .state
            .lock()
            .expect("state lock")
            .rtc
            .disconnect();
        let wanted = connection.keyframes_wanted.load(Ordering::Relaxed);
        if wanted > 0 {
            eprintln!("aspen-capture: the voice server asked for {wanted} keyframes");
        }
    }
}

impl Connection {
    /// Lets str0m act on whatever was just asked of it, and sends what that gives: str0m
    /// schedules from its last input, so a change made through its API waits until the next.
    fn touch(&self) {
        let mut state = self.state.lock().expect("state lock");
        if state
            .rtc
            .handle_input(Input::Timeout(Instant::now()))
            .is_ok()
        {
            self.drain(&mut state);
        }
    }

    /// Polls str0m until it waits, sending each transmission and handling each event, and notes
    /// when it next needs time (`State::next`), which the network thread waits for.
    ///
    /// A timer already due is run at once, again and again until str0m waits for a time to
    /// come: its pacer releases a packet per timer and names when the next is due, so a thread
    /// that ran it only once per wake would send a packet per wake, and Windows wakes a socket's
    /// read timeout only every 15.6 ms or so. Sending would then fall short of the encoder, and
    /// the picture's backlog, and its delay, would grow for as long as the capture ran.
    fn drain(&self, state: &mut State) {
        let mut due_timers = 0;
        loop {
            match state.rtc.poll_output() {
                Ok(Output::Timeout(at)) => {
                    let now = Instant::now();
                    if at > now || due_timers >= MAX_DUE_TIMERS {
                        state.next = Some(at);
                        return;
                    }
                    due_timers += 1;
                    if let Err(error) = state.rtc.handle_input(Input::Timeout(now)) {
                        eprintln!("aspen-capture: the connection failed: {error}");
                        self.stopped.store(true, Ordering::SeqCst);
                        return;
                    }
                }
                Ok(Output::Transmit(transmit)) => {
                    if self
                        .socket
                        .send_to(&transmit.contents, transmit.destination)
                        .is_err()
                    {
                        self.failed_sends.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Ok(Output::Event(event)) => self.event(state, event),
                Err(error) => {
                    eprintln!("aspen-capture: the connection failed: {error}");
                    self.stopped.store(true, Ordering::SeqCst);
                    return;
                }
            }
        }
    }

    fn event(&self, state: &mut State, event: Event) {
        match event {
            Event::Connected => eprintln!("aspen-capture: connected to the voice server"),
            Event::KeyframeRequest(_) => {
                self.keyframes_wanted.fetch_add(1, Ordering::Relaxed);
            }
            Event::EgressBitrateEstimate(BweKind::Twcc { estimate, .. }) => {
                let estimate_kbps = estimate.as_u64() / 1000;
                self.estimate_kbps.store(estimate_kbps, Ordering::Relaxed);
                let Some(steering) = state.steering.as_mut() else {
                    return;
                };
                if let Some(kbps) = steering.follow(estimate_kbps, Instant::now()) {
                    steering.feedback.set_bitrate_kbps(kbps);
                }
            }
            Event::PeerStats(stats) => {
                let mut path = self.path.lock().expect("path lock");
                path.rtt = stats.rtt;
                path.loss = stats.egress_loss_fraction;
                path.sent_bytes = stats.peer_bytes_tx;
            }
            Event::MediaEgressStats(stats) => {
                let video = state
                    .rtc
                    .media(stats.mid)
                    .is_some_and(|media| media.kind() == MediaKind::Video);
                if video {
                    self.path.lock().expect("path lock").video_nacks = stats.nacks;
                }
            }
            _ => {}
        }
    }

    /// The network thread: hands str0m each datagram, and its timers their time, until the
    /// capture ends or the connection dies. It waits for a datagram only until str0m's next
    /// timer, so the pacer sends a frame's packets spread out as it schedules them rather than
    /// in bursts, which a home router drops.
    fn run(self: Arc<Self>) {
        let mut buffer = vec![0u8; DATAGRAM];
        while !self.stopped.load(Ordering::SeqCst) {
            let next = self.state.lock().expect("state lock").next;
            let wait = next
                .map_or(MAX_WAIT, |at| at.saturating_duration_since(Instant::now()))
                .clamp(MIN_WAIT, MAX_WAIT);
            if let Err(error) = self.socket.set_read_timeout(Some(wait)) {
                eprintln!("aspen-capture: the capture's socket failed: {error}");
                break;
            }
            match self.socket.recv_from(&mut buffer) {
                Ok((length, source)) => {
                    let mut state = self.state.lock().expect("state lock");
                    let Ok(contents) = buffer[..length].try_into() else {
                        continue;
                    };
                    let input = Input::Receive(
                        Instant::now(),
                        Receive {
                            proto: Protocol::Udp,
                            source,
                            destination: self.local,
                            contents,
                        },
                    );
                    // str0m is polled after each input: what an input gives is lost if another
                    // comes before the poll.
                    if state.rtc.handle_input(input).is_ok() {
                        self.drain(&mut state);
                    }
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        || error.kind() == std::io::ErrorKind::TimedOut => {}
                // Windows reports an ICMP port unreachable for an earlier datagram as the next
                // read's failure (WSAECONNRESET), which a UDP socket survives: a stray packet
                // to a candidate that is gone ends nothing.
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
                Err(error) => {
                    eprintln!("aspen-capture: the capture's socket failed: {error}");
                    break;
                }
            }
            let mut state = self.state.lock().expect("state lock");
            if !state.rtc.is_alive() {
                eprintln!("aspen-capture: the connection to the voice server ended");
                break;
            }
            if state
                .rtc
                .handle_input(Input::Timeout(Instant::now()))
                .is_ok()
            {
                self.drain(&mut state);
            }
        }
    }
}

/// One stream of the capture, sent on the section of the capture connection that carries its
/// kind. The section is looked up with every frame, so a stream whose section the server offers
/// later (a game's sound after its picture) starts as soon as it is answered, and a frame with
/// no section yet, or before the connection is up, is dropped.
pub struct RtpSender {
    connection: Arc<Connection>,
    kind: StreamKind,
    /// The presentation time of the first frame, which the RTP clock counts from.
    first_pts_us: Mutex<Option<f64>>,
    /// The presentation time of the last frame str0m took, in microseconds.
    last_pts_us: Mutex<Option<f64>>,
    counts: Counts,
}

/// What became of the frames handed to a sender, counted since it started.
#[derive(Default)]
struct Counts {
    /// Taken by str0m, and their bytes.
    sent: AtomicU64,
    sent_bytes: AtomicU64,
    /// Refused by str0m's writer.
    refused: AtomicU64,
    /// With no section to go on yet, or after the connection ended.
    unplaced: AtomicU64,
}

/// A sender's counts at one moment, for the capture's report (`obs::report`).
#[cfg(obs)]
#[derive(Clone, Copy, Default)]
pub struct SendCounts {
    pub sent: u64,
    pub sent_bytes: u64,
    pub refused: u64,
    pub unplaced: u64,
    pub keyframes_wanted: u64,
    pub estimate_kbps: u64,
    pub last_pts_us: Option<f64>,
    pub path: PathStats,
    pub failed_sends: u64,
}

impl RtpSender {
    /// A sender of `kind` on the running capture's connection; a video sender's encoder
    /// bitrate follows the estimate through `feedback`, from `min_kbps` to `max_kbps`.
    pub fn start(
        kind: StreamKind,
        feedback: Arc<dyn Feedback>,
        min_kbps: u32,
        max_kbps: u32,
    ) -> Result<Arc<Self>, String> {
        let connection = CURRENT
            .lock()
            .expect("connection lock")
            .clone()
            .ok_or("the capture's connection has not been answered")?;
        if kind == StreamKind::Video {
            let mut state = connection.state.lock().expect("state lock");
            let mut steering = Steering {
                feedback,
                min_kbps,
                max_kbps,
                last: None,
                set_kbps: max_kbps,
            };
            let estimate = match connection.estimate_kbps.load(Ordering::Relaxed) {
                0 => INITIAL_BITRATE_KBPS,
                known => known,
            };
            steering.set_kbps = steering.target_kbps(estimate);
            state.steering = Some(steering);
            state.rtc.bwe().set_bitrate(
                Bitrate::kbps(u64::from(min_kbps)),
                Bitrate::kbps(u64::from(max_kbps)),
            );
        }
        connection.touch();
        Ok(Arc::new(Self {
            connection,
            kind,
            first_pts_us: Mutex::new(None),
            last_pts_us: Mutex::new(None),
            counts: Counts::default(),
        }))
    }

    /// The bitrate a video sender's encoder starts at: the picture's share of the estimate, so the
    /// first seconds send no more than the path is thought to carry. `None` for a sender that
    /// steers no encoder.
    #[cfg(obs)]
    pub fn starting_kbps(&self) -> Option<u32> {
        let state = self.connection.state.lock().expect("state lock");
        match self.kind {
            StreamKind::Video => state.steering.as_ref().map(|steering| steering.set_kbps),
            StreamKind::Audio => None,
        }
    }

    #[cfg(obs)]
    pub fn counts(&self) -> SendCounts {
        let counts = &self.counts;
        SendCounts {
            sent: counts.sent.load(Ordering::Relaxed),
            sent_bytes: counts.sent_bytes.load(Ordering::Relaxed),
            refused: counts.refused.load(Ordering::Relaxed),
            unplaced: counts.unplaced.load(Ordering::Relaxed),
            keyframes_wanted: self.connection.keyframes_wanted.load(Ordering::Relaxed),
            estimate_kbps: self.connection.estimate_kbps.load(Ordering::Relaxed),
            last_pts_us: *self.last_pts_us.lock().expect("pts lock"),
            path: *self.connection.path.lock().expect("path lock"),
            failed_sends: self.connection.failed_sends.load(Ordering::Relaxed),
        }
    }

    /// Sends one encoded frame: Annex B NAL units, with the parameter sets in front of
    /// keyframes, or an Opus packet, at the presentation time it was stamped with: a frame
    /// known only to exist by now, as one an encoder has just handed over.
    #[cfg(obs)]
    pub fn send_frame(&self, data: &[u8], pts_us: f64) {
        self.send_frame_captured(data, pts_us, Instant::now());
    }

    /// Sends one encoded frame as `send_frame` does, known to have been captured by
    /// `captured`, no later than now: its first sample's capture time, where the source says.
    pub fn send_frame_captured(&self, data: &[u8], pts_us: f64, captured: Instant) {
        let since_first = {
            let mut first = self.first_pts_us.lock().expect("pts lock");
            pts_us - *first.get_or_insert(pts_us)
        };
        let rate = self.kind.clock_rate();
        let samples = (since_first.max(0.0) * f64::from(rate.get()) / 1e6) as u64;
        let connection = &self.connection;
        let captured = place(
            &mut connection.epoch.lock().expect("epoch lock"),
            pts_us,
            captured.min(Instant::now()),
        );
        let counts = &self.counts;
        if connection.stopped.load(Ordering::SeqCst) {
            counts.unplaced.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let mut state = connection.state.lock().expect("state lock");
        let State { rtc, mids, .. } = &mut *state;
        let writer = mids
            .iter()
            .copied()
            .find(|&mid| {
                rtc.media(mid).is_some_and(|media| {
                    media.kind() == self.kind.media_kind()
                        && media.direction() == Direction::SendOnly
                })
            })
            .and_then(|mid| rtc.writer(mid));
        let Some(writer) = writer else {
            counts.unplaced.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let Some(pt) = writer
            .payload_params()
            .find(|params| params.spec().codec == self.kind.codec())
            .map(|params| params.pt())
        else {
            counts.unplaced.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let time = MediaTime::new(samples, rate);
        match writer.write(pt, captured, time, data) {
            Ok(()) => {
                *self.last_pts_us.lock().expect("pts lock") = Some(pts_us);
                counts.sent.fetch_add(1, Ordering::Relaxed);
                counts
                    .sent_bytes
                    .fetch_add(data.len() as u64, Ordering::Relaxed);
                connection.drain(&mut state);
            }
            Err(error) => {
                // Said once a capture, and counted after: a writer that refuses one frame tends
                // to refuse them all.
                if counts.refused.fetch_add(1, Ordering::Relaxed) == 0 {
                    eprintln!(
                        "aspen-capture: str0m refused a {} frame: {error}",
                        self.kind
                    );
                }
            }
        }
    }

    /// Stops steering the encoder; the connection itself ends with the capture (`close`).
    pub fn stop(&self) {
        if self.kind == StreamKind::Video {
            self.connection.state.lock().expect("state lock").steering = None;
        }
    }
}

/// The instant a frame presented at `pts_us`, and captured by `captured`, is stamped with on
/// the capture's `epoch`, which maps presentation times onto this machine's clock. The epoch
/// is anchored at the first frame, and moves to any frame captured sooner than it maps that
/// frame: so every stamp is at or before its frame's capture, never a time not yet come, for
/// which str0m's sender reports give no RTP time, and the mapping keeps the soonest any frame
/// has shown.
fn place(epoch: &mut Option<(f64, Instant)>, pts_us: f64, captured: Instant) -> Instant {
    let (first_pts, first_at) = *epoch.get_or_insert((pts_us, captured));
    let offset = Duration::from_secs_f64((pts_us - first_pts).abs() / 1e6);
    let mapped = if pts_us >= first_pts {
        first_at + offset
    } else {
        first_at.checked_sub(offset).unwrap_or(first_at)
    };
    if mapped > captured {
        *epoch = Some((pts_us, captured));
        captured
    } else {
        mapped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_placed_by_its_capture_on_the_soonest_mapping() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut epoch = None;
        assert_eq!(place(&mut epoch, 0., start), start);
        // Captured later than its mapping: stamped by the mapping, which stands.
        assert_eq!(place(&mut epoch, 20_000., start + ms(23)), start + ms(20));
        // Captured sooner than its mapping: the mapping moves to it.
        assert_eq!(place(&mut epoch, 40_000., start + ms(38)), start + ms(38));
        assert_eq!(place(&mut epoch, 60_000., start + ms(61)), start + ms(58));
    }

    struct Ignored;

    impl Feedback for Ignored {
        fn set_bitrate_kbps(&self, _: u32) {}
    }

    fn steering(set_kbps: u32) -> Steering {
        Steering {
            feedback: Arc::new(Ignored),
            min_kbps: 500,
            max_kbps: 12_000,
            last: None,
            set_kbps,
        }
    }

    #[test]
    fn the_picture_takes_its_share_of_the_estimate_within_its_limits() {
        let steering = steering(0);
        assert_eq!(steering.target_kbps(10_000), 8_000);
        assert_eq!(steering.target_kbps(100), 500);
        assert_eq!(steering.target_kbps(0), 500);
        assert_eq!(steering.target_kbps(100_000), 12_000);
        assert_eq!(steering.target_kbps(u64::MAX), 12_000);
    }

    #[test]
    fn a_sharp_fall_is_followed_at_once_and_a_slight_one_waits() {
        let start = Instant::now();
        let mut steering = steering(8_000);
        assert_eq!(steering.follow(10_000, start), None, "unchanged");
        assert_eq!(steering.follow(5_000, start), Some(4_000));
        // Another sharp fall within the interval is followed too.
        let soon = start + Duration::from_millis(10);
        assert_eq!(steering.follow(2_500, soon), Some(2_000));
        // A fall of a tenth or less waits for the interval.
        assert_eq!(steering.follow(2_300, soon), None);
        assert_eq!(steering.set_kbps, 2_000);
        let later = soon + BITRATE_UPDATE_INTERVAL;
        assert_eq!(steering.follow(2_300, later), Some(1_840));
    }

    #[test]
    fn a_rising_estimate_is_followed_at_most_every_interval() {
        let start = Instant::now();
        let mut steering = steering(4_000);
        assert_eq!(steering.follow(6_250, start), Some(5_000), "the first rise");
        let soon = start + BITRATE_UPDATE_INTERVAL - Duration::from_millis(1);
        assert_eq!(steering.follow(10_000, soon), None);
        assert_eq!(steering.set_kbps, 5_000);
        let later = start + BITRATE_UPDATE_INTERVAL;
        assert_eq!(steering.follow(10_000, later), Some(8_000));
    }
}
