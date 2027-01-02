//! A synthetic client: a str0m peer connection on a socket of its own, answering the server's
//! offers as a browser does, sending Opus- and H.264-shaped media on the sections offered for
//! it, and counting what arrives. The media threads' tests, the voice server's capacity
//! estimate, and the bench's simulated participants all run on it. It carries no real sound or
//! picture: an Opus frame is its size in filler, and a video frame its packets, an SPS and a
//! PPS leading each second's keyframe, as an encoder's do.
//!
//! How offers reach it and its answers go back is its user's: a test hands them over in
//! process, the bench over the voice server's signalling socket.
//!
//! Beside it, `resident_bytes` measures the process for the tests that bound what a flood or a
//! loss may grow it by.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use str0m::change::SdpOffer;
use str0m::format::Codec;
use str0m::media::Mid;
use str0m::net::{Protocol, Receive, TcpType};
use str0m::rtp::{ExtensionValues, RtpWrite, SeqNo, Ssrc};
use str0m::{Candidate, Event as RtcEvent, Input, Output, Rtc};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot};

/// The largest RTP payload sent, below a typical path MTU.
pub const MAX_PAYLOAD: usize = 1100;

/// What a peer sends on one section.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Synthetic {
    /// Opus in 20 ms frames at `kbps`, each carrying `level` (RFC 6464 dBov, `None` sends none).
    Audio { kbps: f64, level: Option<i8> },
    /// H.264 at `kbps` and `fps`, a keyframe each second.
    Video { kbps: f64, fps: f64 },
}

impl Synthetic {
    /// A microphone at 64 kbit/s, loud enough to count as speaking.
    pub const VOICE: Synthetic = Synthetic::Audio {
        kbps: 64.0,
        level: Some(-20),
    };
    /// A shared screen at 2.5 Mbit/s and 30 frames a second.
    pub const SCREEN: Synthetic = Synthetic::Video {
        kbps: 2500.0,
        fps: 30.0,
    };

    /// Bytes a frame carries, and frames a second.
    pub fn frame(self) -> (usize, f64) {
        let (kbps, fps) = match self {
            Synthetic::Audio { kbps, .. } => (kbps, 50.0),
            Synthetic::Video { kbps, fps } => (kbps, fps),
        };
        (((kbps * 1000.0 / 8.0 / fps) as usize).max(1), fps)
    }

    /// Media packets a second: a keyframe adds an SPS and a PPS.
    pub fn packets_per_second(self) -> f64 {
        let (bytes, fps) = self.frame();
        let extra = if matches!(self, Synthetic::Video { .. }) {
            2.0
        } else {
            0.0
        };
        bytes.div_ceil(MAX_PAYLOAD) as f64 * fps + extra
    }
}

/// One packet a peer received, for a test that looks at each (`PeerOptions::detail`).
#[derive(Debug, Clone)]
pub struct Received {
    pub mid: String,
    pub ssrc: u32,
    pub seq: u64,
    pub timestamp: u32,
    pub csrc: Vec<u32>,
    pub audio_level: Option<i8>,
    pub first_byte: u8,
    pub at: Instant,
}

/// What a peer has done, counted as it goes.
#[derive(Debug, Default)]
pub struct Counters {
    pub connected: AtomicBool,
    pub received: AtomicU64,
    /// Media bytes written, RTP payloads alone.
    pub sent_bytes: AtomicU64,
    /// The latest round-trip time the server's receiver reports gave, in microseconds; zero
    /// before one has, or without `PeerOptions::stats`.
    pub rtt_micros: AtomicU64,
    /// RTP packets `Peer::lose` kept from the server.
    pub lost: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PeerOptions {
    /// Reach the server over TCP alone, as a client whose network blocks UDP.
    pub tcp: bool,
    /// Hand every packet received to `Peer::received`, not only count it.
    pub detail: bool,
    /// Read str0m's statistics each second, for the round-trip time (`Counters::rtt_micros`).
    pub stats: bool,
}

enum ToPeer {
    Offer {
        sdp: String,
        reply: oneshot::Sender<Result<String, String>>,
    },
    Send {
        mid: String,
        media: Synthetic,
    },
    Stop {
        mid: String,
    },
    Lose {
        packets: u64,
    },
    Ssrc {
        mid: String,
        reply: oneshot::Sender<Option<u32>>,
    },
    ReceiveStreams {
        ssrcs: Vec<u32>,
        reply: oneshot::Sender<usize>,
    },
    OpenStream {
        reply: oneshot::Sender<Option<tokio::net::TcpStream>>,
    },
    CheckFromNewPort {
        reply: oneshot::Sender<Option<UdpSocket>>,
    },
    Silence,
}

/// A running peer; dropping it stops it.
pub struct Peer {
    commands: mpsc::UnboundedSender<ToPeer>,
    pub counters: Arc<Counters>,
    /// Every packet received, when the peer was made with `detail`.
    pub received: mpsc::UnboundedReceiver<Received>,
}

impl Peer {
    /// Starts a peer on loopback. It must run inside a Tokio runtime.
    pub fn start(options: PeerOptions) -> Self {
        let (commands, received_commands) = mpsc::unbounded_channel();
        let (received_tx, received) = mpsc::unbounded_channel();
        let counters = Arc::new(Counters::default());
        tokio::spawn(run(
            received_commands,
            options,
            Arc::clone(&counters),
            options.detail.then_some(received_tx),
        ));
        Self {
            commands,
            counters,
            received,
        }
    }

    /// The answer to `sdp`, an offer from the server, or why it could not be answered.
    pub async fn answer(&self, sdp: String) -> Result<String, String> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(ToPeer::Offer { sdp, reply })
            .map_err(|_| "the peer has stopped".to_string())?;
        answer
            .await
            .map_err(|_| "the peer has stopped".to_string())?
    }

    /// Sends `media` on the section `mid` until stopped. Sending on a section that sends already
    /// changes what it sends, its numbering running on.
    pub fn send(&self, mid: &str, media: Synthetic) {
        let _ = self.commands.send(ToPeer::Send {
            mid: mid.into(),
            media,
        });
    }

    pub fn stop(&self, mid: &str) {
        let _ = self.commands.send(ToPeer::Stop { mid: mid.into() });
    }

    /// Keeps the next `packets` RTP packets the peer sends over UDP from the server, as a path
    /// that loses them does: str0m numbers them as sent. Its RTCP, STUN and DTLS still go, and
    /// `Counters::lost` counts what was kept back.
    pub fn lose(&self, packets: u64) {
        let _ = self.commands.send(ToPeer::Lose { packets });
    }

    /// The SSRC the peer sends `mid` with.
    pub async fn ssrc(&self, mid: &str) -> Option<u32> {
        let (reply, ssrc) = oneshot::channel();
        self.commands
            .send(ToPeer::Ssrc {
                mid: mid.into(),
                reply,
            })
            .ok()?;
        ssrc.await.ok().flatten()
    }

    /// How many of `ssrcs` the peer holds a receive stream for; `None` once it has stopped.
    pub async fn receive_streams(&self, ssrcs: &[u32]) -> Option<usize> {
        let (reply, count) = oneshot::channel();
        self.commands
            .send(ToPeer::ReceiveStreams {
                ssrcs: ssrcs.to_vec(),
                reply,
            })
            .ok()?;
        count.await.ok()
    }

    /// Opens another TCP stream to the server, as a client reaching it over TCP does from each
    /// of its addresses, and sends on it the last ICE binding request the peer sent: the server
    /// takes the stream as this peer's connection's. The peer sends nothing more on it, and
    /// hands it back for the caller to watch. `None` when the peer has sent no binding request
    /// over TCP.
    pub async fn open_stream(&self) -> Option<tokio::net::TcpStream> {
        let (reply, stream) = oneshot::channel();
        self.commands.send(ToPeer::OpenStream { reply }).ok()?;
        stream.await.ok()?
    }

    /// Sends the last ICE binding request the peer sent over UDP again from a new port, as a
    /// client whose NAT maps it anew does: the server pairs the new address with this peer's
    /// connection. Hands the socket back, so that the port stays taken. `None` when the peer
    /// has sent no binding request over UDP.
    pub async fn check_from_new_port(&self) -> Option<UdpSocket> {
        let (reply, socket) = oneshot::channel();
        self.commands
            .send(ToPeer::CheckFromNewPort { reply })
            .ok()?;
        socket.await.ok()?
    }

    /// Stops the peer, as a client that vanishes does: it sends and answers nothing more.
    pub fn silence(&self) {
        let _ = self.commands.send(ToPeer::Silence);
    }

    /// Every packet received since the last call, for a peer made with `detail`.
    pub fn drain(&mut self) -> Vec<Received> {
        let mut all = Vec::new();
        while let Ok(packet) = self.received.try_recv() {
            all.push(packet);
        }
        all
    }
}

struct Sending {
    mid: Mid,
    media: Synthetic,
    seq: u64,
    timestamp: u32,
    frame: u64,
    due: Instant,
}

/// A TCP stream to the server, and what has arrived on it not yet framed.
struct Framed {
    stream: tokio::net::TcpStream,
    peer: SocketAddr,
    read: Vec<u8>,
}

/// This process's resident memory, in bytes: the resident pages `/proc/self/statm` counts, at the
/// system's page size.
#[cfg(target_os = "linux")]
pub fn resident_bytes() -> u64 {
    let statm = std::fs::read_to_string("/proc/self/statm").expect("/proc/self/statm");
    let pages: u64 = statm
        .split_whitespace()
        .nth(1)
        .and_then(|pages| pages.parse().ok())
        .expect("statm's resident pages");
    // SAFETY: `sysconf` takes a name alone, and returns its value or -1.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    pages * u64::try_from(page_size).expect("the system's page size")
}

/// The whole RFC 4571 packets that arrive next; a closed stream gives none, for ever.
async fn read_framed(stream: &mut Option<Framed>) -> Vec<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let Some(framed) = stream.as_mut() else {
        return std::future::pending().await;
    };
    let mut buf = [0u8; 4096];
    loop {
        let mut packets = Vec::new();
        while framed.read.len() >= 2 {
            let size = u16::from_be_bytes([framed.read[0], framed.read[1]]) as usize;
            if framed.read.len() < 2 + size {
                break;
            }
            packets.push(framed.read[2..2 + size].to_vec());
            framed.read.drain(..2 + size);
        }
        if !packets.is_empty() {
            return packets;
        }
        match framed.stream.read(&mut buf).await {
            Ok(0) | Err(_) => return std::future::pending().await,
            Ok(n) => framed.read.extend_from_slice(&buf[..n]),
        }
    }
}

async fn run(
    mut commands: mpsc::UnboundedReceiver<ToPeer>,
    options: PeerOptions,
    counters: Arc<Counters>,
    received: Option<mpsc::UnboundedSender<Received>>,
) {
    let Ok(socket) = UdpSocket::bind("127.0.0.1:0").await else {
        return;
    };
    let Ok(local) = socket.local_addr() else {
        return;
    };
    // Over TCP: one stream to the server, opened with the first packet for it, and an active
    // candidate (port 9, as RFC 6544 has it) in place of the UDP one. Packets arrive at the
    // candidate str0m knows, whatever port the stream took.
    let tcp_local: SocketAddr = "127.0.0.1:9".parse().expect("an address");
    let mut stream: Option<Framed> = None;
    // The last binding request sent over TCP, framed, which `ToPeer::OpenStream` sends again.
    let mut binding_request: Option<Vec<u8>> = None;
    // The last sent over UDP, and where, which `ToPeer::CheckFromNewPort` sends again.
    let mut udp_binding_request: Option<(Vec<u8>, SocketAddr)> = None;
    let mut rtc = Rtc::builder()
        .set_rtp_mode(true)
        .set_stats_interval(options.stats.then_some(Duration::from_secs(1)))
        .build(Instant::now());
    let candidate = if options.tcp {
        Candidate::builder()
            .tcp()
            .host(tcp_local)
            .tcptype(TcpType::Active)
            .build()
    } else {
        Candidate::host(local, "udp")
    };
    match candidate {
        Ok(candidate) => {
            rtc.add_local_candidate(candidate);
        }
        Err(e) => {
            tracing::warn!("peer candidate: {e}");
            return;
        }
    }
    let mut sending: Vec<Sending> = Vec::new();
    let mut to_lose = 0u64;
    let filler: Arc<[u8]> = vec![0x5a_u8; MAX_PAYLOAD].into();
    let mut buf = vec![0u8; 2048];
    loop {
        let timeout = loop {
            match rtc.poll_output() {
                Ok(Output::Transmit(t)) => {
                    if t.proto == Protocol::Tcp {
                        if stream.is_none() {
                            let Ok(connected) = tokio::net::TcpStream::connect(t.destination).await
                            else {
                                continue;
                            };
                            stream = Some(Framed {
                                stream: connected,
                                peer: t.destination,
                                read: Vec::new(),
                            });
                        }
                        if let Some(framed) = stream.as_mut() {
                            use tokio::io::AsyncWriteExt;
                            let mut packet = (t.contents.len() as u16).to_be_bytes().to_vec();
                            packet.extend_from_slice(&t.contents);
                            let _ = framed.stream.write_all(&packet).await;
                            if is_binding_request(&t.contents) {
                                binding_request = Some(packet);
                            }
                        }
                    } else if to_lose > 0 && is_rtp(&t.contents) {
                        to_lose -= 1;
                        counters.lost.fetch_add(1, Ordering::Relaxed);
                    } else {
                        let _ = socket.send_to(&t.contents, t.destination).await;
                        if is_binding_request(&t.contents) {
                            udp_binding_request = Some((t.contents.to_vec(), t.destination));
                        }
                    }
                }
                Ok(Output::Timeout(at)) => break at,
                Ok(Output::Event(RtcEvent::Connected)) => {
                    counters.connected.store(true, Ordering::Relaxed);
                }
                Ok(Output::Event(RtcEvent::MediaEgressStats(stats))) => {
                    if let Some(rtt) = stats.rtt {
                        counters
                            .rtt_micros
                            .store(rtt.as_micros() as u64, Ordering::Relaxed);
                    }
                }
                Ok(Output::Event(RtcEvent::RtpPacket(packet))) => {
                    counters.received.fetch_add(1, Ordering::Relaxed);
                    if let Some(received) = &received {
                        let ssrc = *packet.header.ssrc;
                        let mid = rtc
                            .direct_api()
                            .stream_rx(&Ssrc::from(ssrc))
                            .map(|s| s.mid().to_string())
                            .unwrap_or_default();
                        let _ = received.send(Received {
                            mid,
                            ssrc,
                            seq: *packet.seq_no,
                            timestamp: packet.header.timestamp,
                            csrc: packet.header.csrc[..packet.header.csrc_count].to_vec(),
                            audio_level: packet.header.ext_vals.audio_level,
                            first_byte: packet.payload.first().copied().unwrap_or_default(),
                            at: Instant::now(),
                        });
                    }
                }
                Ok(Output::Event(_)) => {}
                Err(e) => {
                    tracing::warn!("peer: {e}");
                    return;
                }
            }
        };
        let due = sending.iter().map(|s| s.due).min();
        let wake = due.map_or(timeout, |due| due.min(timeout));
        tokio::select! {
            packets = read_framed(&mut stream), if stream.is_some() => {
                let Some(peer) = stream.as_ref().map(|s| s.peer) else { continue };
                for packet in packets {
                    let Ok(contents) = packet.as_slice().try_into() else { continue };
                    let input = Input::Receive(Instant::now(), Receive {
                        proto: Protocol::Tcp, source: peer, destination: tcp_local, contents,
                    });
                    if rtc.handle_input(input).is_err() {
                        return;
                    }
                }
            }
            read = socket.recv_from(&mut buf) => {
                let Ok((n, source)) = read else { continue };
                let Ok(contents) = buf[..n].try_into() else { continue };
                let input = Input::Receive(Instant::now(), Receive {
                    proto: Protocol::Udp, source, destination: local, contents,
                });
                if rtc.handle_input(input).is_err() {
                    return;
                }
            }
            command = commands.recv() => {
                let Some(command) = command else { return };
                match command {
                    ToPeer::Offer { sdp, reply } => {
                        let answer = SdpOffer::from_sdp_string(&sdp)
                            .map_err(|e| e.to_string())
                            .and_then(|offer| {
                                rtc.sdp_api().accept_offer(offer).map_err(|e| e.to_string())
                            })
                            .map(|answer| answer.to_sdp_string());
                        let _ = reply.send(answer);
                    }
                    ToPeer::Send { mid, media } => {
                        // What a section already sends goes on in its numbering: the server's
                        // SRTP drops numbers it has had on an SSRC as replays.
                        let (seq, timestamp, frame) = sending
                            .iter()
                            .find(|s| s.mid.to_string() == mid)
                            .map_or((1, 0, 0), |s| (s.seq, s.timestamp, s.frame));
                        sending.retain(|s| s.mid.to_string() != mid);
                        sending.push(Sending {
                            mid: mid.as_str().into(),
                            media,
                            seq,
                            timestamp,
                            frame,
                            due: Instant::now(),
                        });
                    }
                    ToPeer::Stop { mid } => sending.retain(|s| s.mid.to_string() != mid),
                    ToPeer::Lose { packets } => to_lose += packets,
                    ToPeer::Ssrc { mid, reply } => {
                        let ssrc = rtc
                            .direct_api()
                            .stream_tx_by_mid(mid.as_str().into(), None)
                            .map(|s| *s.ssrc());
                        let _ = reply.send(ssrc);
                    }
                    ToPeer::ReceiveStreams { ssrcs, reply } => {
                        let mut api = rtc.direct_api();
                        let held = ssrcs
                            .into_iter()
                            .filter(|ssrc| api.stream_rx(&(*ssrc).into()).is_some())
                            .count();
                        let _ = reply.send(held);
                    }
                    ToPeer::OpenStream { reply } => {
                        use tokio::io::AsyncWriteExt;
                        let opened = match (stream.as_ref(), binding_request.as_ref()) {
                            (Some(framed), Some(request)) => {
                                match tokio::net::TcpStream::connect(framed.peer).await {
                                    Ok(mut opened) => {
                                        opened.write_all(request).await.ok().map(|()| opened)
                                    }
                                    Err(_) => None,
                                }
                            }
                            (None, _) | (_, None) => None,
                        };
                        let _ = reply.send(opened);
                    }
                    ToPeer::CheckFromNewPort { reply } => {
                        let sent = match &udp_binding_request {
                            Some((request, to)) => match UdpSocket::bind("127.0.0.1:0").await {
                                Ok(other) => other.send_to(request, to).await.ok().map(|_| other),
                                Err(_) => None,
                            },
                            None => None,
                        };
                        let _ = reply.send(sent);
                    }
                    ToPeer::Silence => return,
                }
                // str0m schedules from its last input: a change (an answer given, say) is
                // acted on once it is given the time.
                if rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
                    return;
                }
            }
            _ = tokio::time::sleep_until(wake.into()) => {
                let now = Instant::now();
                for s in &mut sending {
                    if s.due <= now {
                        let bytes = write_frame(&mut rtc, s, now, &filler);
                        counters.sent_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
                    }
                }
                if rtc.handle_input(Input::Timeout(now)).is_err() {
                    return;
                }
            }
        }
    }
}

/// Whether a packet is a STUN binding request: a STUN message's type is its first two bytes.
fn is_binding_request(packet: &[u8]) -> bool {
    packet.starts_with(&[0x00, 0x01])
}

/// Whether a datagram is RTP rather than RTCP, STUN, or DTLS: RFC 7983's range of first bytes
/// for RTP and RTCP, less RFC 5761's packet types for RTCP.
fn is_rtp(datagram: &[u8]) -> bool {
    matches!(datagram, [128..=191, second, ..] if !(192..=223).contains(second))
}

/// Writes the frame `s` is due to send; the payload bytes written.
fn write_frame(rtc: &mut Rtc, s: &mut Sending, now: Instant, filler: &Arc<[u8]>) -> usize {
    let (codec, clock) = match s.media {
        Synthetic::Audio { .. } => (Codec::Opus, 48_000),
        Synthetic::Video { .. } => (Codec::H264, 90_000),
    };
    // A payload type the server offered for this section, as a browser chooses one.
    let offered: Vec<_> = rtc
        .media(s.mid)
        .map(|m| m.remote_pts().to_vec())
        .unwrap_or_default();
    let Some(pt) = rtc
        .codec_config()
        .params()
        .iter()
        .find(|p| p.spec().codec == codec && offered.contains(&p.pt()))
        .map(|p| p.pt())
    else {
        return 0;
    };
    let (bytes, fps) = s.media.frame();
    let mut api = rtc.direct_api();
    let Some(tx) = api.stream_tx_by_mid(s.mid, None) else {
        return 0;
    };
    let (video, level) = match s.media {
        Synthetic::Audio { level, .. } => (false, level),
        Synthetic::Video { .. } => (true, None),
    };
    let keyframe = video && s.frame.is_multiple_of(fps as u64);
    let mut packet = |seq: &mut u64, first: u8, size: usize, marker: bool| {
        let mut payload = Vec::with_capacity(size);
        payload.push(first);
        payload.extend_from_slice(&filler[..size.max(1) - 1]);
        tx.write_rtp(
            RtpWrite::new(pt, SeqNo::from(*seq), s.timestamp, now, payload)
                .marker(marker)
                .ext_vals(ExtensionValues {
                    audio_level: level,
                    // str0m writes a level only with its voice activity flag, as browsers send.
                    voice_activity: level.map(|dbov| dbov > -50),
                    ..Default::default()
                })
                .nackable(video),
        );
        *seq += 1;
    };
    if keyframe {
        packet(&mut s.seq, 0x67, 16, false);
        packet(&mut s.seq, 0x68, 4, false);
    }
    let mut left = bytes;
    while left > 0 {
        let size = left.min(MAX_PAYLOAD);
        left -= size;
        let first = match (video, keyframe) {
            (false, _) => 0x78,
            (true, true) => 0x65,
            (true, false) => 0x41,
        };
        packet(&mut s.seq, first, size, video && left == 0);
    }
    s.timestamp = s.timestamp.wrapping_add(clock / fps as u32);
    s.frame += 1;
    s.due += Duration::from_secs_f64(1.0 / fps);
    // A peer that fell behind sends from now rather than in a burst.
    if s.due < now {
        s.due = now;
    }
    bytes
}
