//! One media thread: its sockets, the connections of the calls on it, and forwarding between
//! them.
//!
//! The thread waits in `poll` on its sockets, a waker the rooms write to with each command, and
//! the earliest timeout any connection wants. A datagram goes to the connection its source
//! address was learned for, or, the first time, to the one whose ICE username fragment its STUN
//! request names.
//!
//! Forwarding is packet for packet. Each section a participant receives is an `Out` with its own
//! SSRC; its sequence numbers and RTP timestamps run on unbroken when the source it carries
//! changes (an audio slot moving to another speaker, a video resumed), rebased at the new
//! source's first packet. A video `Out` starts on a keyframe, asking its source for one.

use crate::connection::{Connection, Want};
use crate::keyframe::is_keyframe;
use crate::levels::{INTERVAL, Levels};
use crate::net::{self, Listener, Stream, StreamReadiness};
use crate::panics::{Quiet, quietly};
use crate::sender_clock::SenderClock;
use crate::{CallId, Command, Event, Events, Failure, MediaConfig, ParticipantId};
use aspen_metrics::Seldom;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::io;
use std::net::SocketAddr;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};
use str0m::format::Codec;
use str0m::media::{KeyframeRequestKind, Mid};
use str0m::net::{DatagramRecv, Protocol, Receive, Transmit};
use str0m::rtp::{ExtensionValues, RtpPacket, RtpWrite, SeqNo};
use str0m::{Event as RtcEvent, IceConnectionState, Input};
use uuid::Uuid;
use voice_protocol::signal::{
    ConnectionKind, MediaKind, MediaSource, SectionContent, SlotAssignment,
};

/// How long an offer may go unanswered before its connection counts as failed.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a connection has to complete ICE and DTLS, so a client cannot hold one it never
/// uses: the worst networks a call works over take a few seconds.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// The least time between keyframe requests to one source, however many of its watchers ask.
const KEYFRAME_REQUEST_INTERVAL: Duration = Duration::from_millis(300);
/// The longest the thread sleeps with nothing to do, so a missed wake costs little.
const MAX_SLEEP: Duration = Duration::from_millis(100);
/// The most datagrams a pass reads from one socket. A thread whose sockets fill as fast as it
/// reads them would otherwise never leave the read: no command, timeout, or interval of the
/// speaker levels would be handled while its calls' media came in. What is left is read on the
/// next pass, the wait returning at once while a socket is readable.
const UDP_DATAGRAMS_PER_PASS: usize = 256;
/// How often a fault that a datagram or connection can cause each time is logged at most.
const FAULT_LOG_EVERY: Duration = Duration::from_secs(60);

/// Datagrams str0m panicked parsing.
static PARSE_PANICS: Quiet = Quiet {
    what: "str0m panicked parsing a datagram; dropping it",
    seldom: Seldom::new(FAULT_LOG_EVERY),
};

/// UDP addresses one connection is paired with at once. A client's checks come from each of its
/// candidates (an address per interface and family, the address its NAT maps it to, a relay),
/// and from a new one each time it moves network; past this many, the address the connection
/// last had a packet from longest ago is forgotten for the new one, and a packet from it is taken
/// again only once a check from it names the connection. TCP streams are held to
/// `net::MAX_TCP_STREAMS_PER_CONNECTION` instead.
pub const MAX_ADDRESSES_PER_CONNECTION: usize = 32;
/// Sources in the order a connection's sections are offered.
const SOURCES: [MediaSource; 4] = [
    MediaSource::Microphone,
    MediaSource::Camera,
    MediaSource::Screen,
    MediaSource::ScreenAudio,
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Census {
    pub calls: usize,
    pub participants: usize,
    pub connections: usize,
    pub sections: usize,
    /// Addresses paired with a connection, over UDP and TCP.
    pub addresses: usize,
    pub tcp_streams: usize,
    /// TCP streams open that no connection has taken a packet of.
    pub unidentified_tcp_streams: usize,
    /// Bytes the thread has allocated and not freed, by jemalloc's count of its own
    /// allocations: what its connections hold, whatever else the process allocates. `None`
    /// without the `jemalloc` feature.
    pub allocated_bytes: Option<u64>,
}

/// Raised when any media thread ends, which the server treats as fatal.
#[derive(Default)]
pub struct Stopped {
    raised: AtomicBool,
    notify: tokio::sync::Notify,
}

impl Stopped {
    fn raise(&self) {
        self.raised.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.raised.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }
}

/// Raises `Stopped` when the thread's body ends, by returning or by panicking.
struct RaiseOnDrop(Arc<Stopped>);

impl Drop for RaiseOnDrop {
    fn drop(&mut self) {
        self.0.raise();
    }
}

pub struct Handle {
    commands: mpsc::Sender<Command>,
    waker: UnixDatagram,
    /// How many participants the thread holds, as it last counted them, and calls placed on it
    /// since whose first participant it has not yet seated (`Media::assign`).
    pub participants: Arc<AtomicUsize>,
}

impl Handle {
    pub fn start(config: &MediaConfig, index: usize, stopped: Arc<Stopped>) -> io::Result<Self> {
        // Port 0 gives every thread a free port of its own, as tests want.
        let port = if config.first_port == 0 {
            0
        } else {
            u16::try_from(index)
                .ok()
                .and_then(|i| config.first_port.checked_add(i))
                .ok_or_else(|| io::Error::other("the media threads' ports run past 65535"))?
        };
        let listeners = config
            .addresses
            .iter()
            .map(|address| Listener::bind(address.ip, address.announced, port))
            .collect::<io::Result<Vec<_>>>()?;
        let (waker, woken) = UnixDatagram::pair()?;
        waker.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        let (commands, received) = mpsc::channel();
        let participants = Arc::new(AtomicUsize::new(0));
        let thread = Thread::new(
            config.clone(),
            listeners,
            woken,
            received,
            StreamReadiness::new()?,
            Arc::clone(&participants),
        );
        std::thread::Builder::new()
            .name(format!("aspen-media-{index}"))
            .spawn(move || {
                let _raise = RaiseOnDrop(stopped);
                thread.run();
            })?;
        Ok(Self {
            commands,
            waker,
            participants,
        })
    }

    pub fn send(&self, command: Command) -> bool {
        if self.commands.send(command).is_err() {
            return false;
        }
        // A full buffer means a wake is already waiting.
        let _ = self.waker.send(&[0]);
        true
    }
}

/// What this thread has allocated less what it has freed, by jemalloc's counters for it.
#[cfg(feature = "jemalloc")]
fn thread_allocated_bytes() -> Option<u64> {
    let allocated = tikv_jemalloc_ctl::thread::allocatedp::read().ok()?.get();
    let freed = tikv_jemalloc_ctl::thread::deallocatedp::read().ok()?.get();
    Some(allocated.saturating_sub(freed))
}

#[cfg(not(feature = "jemalloc"))]
fn thread_allocated_bytes() -> Option<u64> {
    None
}

type SourceKey = (ParticipantId, MediaSource);
/// How packets reach a connection: the protocol, the local address, and the client's.
type AddressKey = (Protocol, SocketAddr, SocketAddr);

/// The connection an address is paired with, and when it last had a packet from there.
struct Pairing {
    conn: usize,
    used: Instant,
}
/// The sections a connection should hold.
type Wanted = Vec<Want>;

/// Which of a connection's address keys to forget once one more is added (`paired`, the key
/// added last): none while its UDP keys are within `MAX_ADDRESSES_PER_CONNECTION`, and otherwise
/// the UDP key it had a packet from longest ago (`used`), the earlier in `paired` on a tie, so
/// never the key just added, whose time is now.
///
/// A TCP key is never forgotten while its stream is open: streams are held to their own share,
/// and a stream whose key went could be paired with another connection by its next check while
/// still this one's (`Stream::connection`).
fn address_to_forget(
    paired: &[AddressKey],
    used: impl Fn(&AddressKey) -> Option<Instant>,
) -> Option<usize> {
    let udp = |key: &&AddressKey| key.0 == Protocol::Udp;
    if paired.iter().filter(udp).count() <= MAX_ADDRESSES_PER_CONNECTION {
        return None;
    }
    paired
        .iter()
        .enumerate()
        .filter(|(_, key)| udp(key))
        .min_by_key(|(_, key)| used(key))
        .map(|(at, _)| at)
}

/// The most audio a section holds for its occupant while the offer that moves the section into
/// another stream (its occupant's camera's, or its own) is answered: a second, at 20 ms a packet.
/// What comes before is dropped; what is held is sent on once the answer comes, a round trip later
/// than it would have been.
const HELD_AUDIO_PACKETS: usize = 50;

/// The stream a receiver plays a person's camera in, and their voice while it watches the camera.
fn camera_stream(user: Uuid) -> String {
    format!("{user}-camera")
}

/// The stream an audio slot is in while its occupant's camera is not watched: its own, so that a
/// new occupant takes it over with no offer.
fn slot_stream(slot: u8) -> String {
    format!("slot-{slot}")
}

/// The stream a receiver plays a person's share, its picture and its sound, in.
fn share_stream(user: Uuid) -> String {
    format!("{user}-share")
}

/// A section a receiver is sent, and where its numbering stands.
struct Out {
    content: SectionContent,
    kind: MediaKind,
    /// The source it carries now; `None` until its first packet, and again whenever it must
    /// start over (a new source, a resume).
    source: Option<SourceKey>,
    /// How the source's sequence numbers become this section's (`Out::number`).
    numbering: Numbering,
    /// `numbering` as it stood before the source's numbering last jumped, for the packets that
    /// come back to it.
    before_jump: Option<Numbering>,
    sent: SentNumbers,
    ts_offset: u32,
    last_ts: u32,
    last_at: Option<Instant>,
    /// Whether the client wants it (`setReceiving`).
    receiving: bool,
    /// The offer that gave it its content and stream; nothing is sent on it before that offer's
    /// answer, so a receiver knows whose media it carries before any arrives.
    revision: u64,
    /// Audio for it that came while that offer was unanswered, sent on with the answer.
    held: VecDeque<Forwarded>,
    /// Its section is idle: nothing is routed to it, and it keeps its numbering for whatever
    /// takes the section over, on the same SSRC unless that moves it into another stream. A
    /// receiver's SRTP refuses numbers below those it has had on an SSRC as replays, so a
    /// section numbered from the start again would be dropped until it caught up.
    idle: bool,
}

struct Sending {
    external: bool,
    paused: bool,
    live: bool,
    ssrc: Option<u32>,
    /// The sender's reports of the stream `ssrc` names, fitted to tell when it captured each
    /// packet (`SenderClock`).
    reports: SenderClock,
    levels: Levels,
    last_keyframe_request: Option<Instant>,
}

struct Participant {
    call: CallId,
    user: Uuid,
    events: Events,
    conn: usize,
    capture: Option<usize>,
    sending: HashMap<MediaSource, Sending>,
    watch: Vec<(Uuid, MediaSource)>,
    outs: HashMap<Mid, Out>,
    /// The participant each audio slot carries.
    slots: Vec<Option<ParticipantId>>,
    deafened: bool,
    /// On hold: nothing is sent to it (`Command::SetHeld`).
    on_hold: bool,
    speaking: bool,
    /// The sources whose routes name this participant as a receiver.
    routed: Vec<SourceKey>,
    /// Whose voice, and whose share's sound, this participant has silenced (blocked, or set to
    /// nothing): never put in its slots nor offered, so none of it can reach it.
    silenced_voices: HashSet<Uuid>,
    silenced_shares: HashSet<Uuid>,
    /// How this participant's own clock (its sender reports) maps onto the server's, so what it
    /// sends is forwarded with the timing it captured it at: the first report's time and when it
    /// arrived. One for every connection of the participant, so its streams keep their timing
    /// against each other.
    clock: Option<(SystemTime, Instant)>,
}

impl Participant {
    fn tell(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn conn_of(&self, kind: ConnectionKind) -> Option<usize> {
        match kind {
            ConnectionKind::Call => Some(self.conn),
            ConnectionKind::Capture => self.capture,
        }
    }
}

#[derive(Default)]
struct Call {
    /// In the order they joined.
    participants: Vec<ParticipantId>,
    by_user: HashMap<Uuid, ParticipantId>,
}

#[derive(Clone, Copy)]
struct Route {
    receiver: ParticipantId,
    mid: Mid,
}

/// Puts each listener's UDP and TCP sockets on `fds` for the thread's wait, a TCP one whose
/// accept is backing off as -1, which `ppoll` passes over, and gives the soonest instant one of
/// those may be tried again.
fn watch_listeners(
    listeners: &[Listener],
    now: Instant,
    fds: &mut Vec<libc::pollfd>,
) -> Option<Instant> {
    let mut resumes: Option<Instant> = None;
    for listener in listeners {
        let paused = listener.accept_backoff.paused_until(now);
        if let Some(until) = paused {
            resumes = Some(resumes.map_or(until, |soonest| soonest.min(until)));
        }
        let tcp = if paused.is_some() {
            -1
        } else {
            listener.tcp.as_raw_fd()
        };
        for fd in [listener.udp.as_raw_fd(), tcp] {
            fds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
        }
    }
    resumes
}

/// Waits until one of `fds` is ready or `timeout` passes. Connections' timeouts are often less
/// than a millisecond away: on Linux `ppoll` waits to the nanosecond, and elsewhere `poll` waits
/// the whole millisecond rather than none, either way never spinning until a timeout is due.
fn sleep_on(fds: &mut [libc::pollfd], timeout: Duration) {
    #[cfg(target_os = "linux")]
    {
        let timeout = libc::timespec {
            tv_sec: timeout.as_secs() as libc::time_t,
            tv_nsec: libc::c_long::from(timeout.subsec_nanos()),
        };
        // SAFETY: `fds` is a valid array of `fds.len()` pollfds, and `timeout` a timespec,
        // both outliving the call.
        unsafe {
            libc::ppoll(
                fds.as_mut_ptr(),
                fds.len() as libc::nfds_t,
                &timeout,
                std::ptr::null(),
            )
        };
    }
    #[cfg(not(target_os = "linux"))]
    {
        let millis = timeout.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32;
        // SAFETY: `fds` is a valid array of `fds.len()` pollfds that outlives the call.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) };
    }
}

/// What a section needs of a packet it forwards, copied once for every receiver (and kept, for
/// a section that holds it).
#[derive(Clone)]
struct Forwarded {
    key: SourceKey,
    ssrc: u32,
    sequence: u64,
    timestamp: u32,
    marker: bool,
    payload_type: u8,
    codec: Option<Codec>,
    keyframe: bool,
    audio_level: Option<i8>,
    voice_activity: Option<bool>,
    payload: Arc<[u8]>,
    /// When it was captured, on the server's clock (`SenderClock::sent_at`, `on_server_clock`).
    /// Every stream of one sender keeps its timing against the others this way, whatever the
    /// network or the sender's encoders add to one of them, so a receiver synchronizes them.
    wallclock: Instant,
}

enum Sent {
    Written,
    /// A video section starting on a new source, which waits for its keyframe.
    WantsKeyframe,
    Not,
}

/// `sent`, a time on the sender's clock, on this server's: `clock` pairs a time of the sender's
/// with the moment it arrived, the soonest any packet has arrived after it was sent, so no packet
/// is placed after its arrival. str0m's sender reports carry a stream forward from its last
/// packet's time to the report's, and a time not yet come gives them no RTP time at all, which
/// a receiver cannot synchronize by. A packet sooner than any before moves the pairing earlier,
/// for every stream of the sender alike.
fn on_server_clock(
    clock: &mut Option<(SystemTime, Instant)>,
    sent: SystemTime,
    arrived: Instant,
) -> Instant {
    let (first, first_arrived) = *clock.get_or_insert((sent, arrived));
    let mapped = match sent.duration_since(first) {
        Ok(later) => first_arrived + later,
        Err(earlier) => first_arrived
            .checked_sub(earlier.duration())
            .unwrap_or(first_arrived),
    };
    if mapped > arrived {
        *clock = Some((sent, arrived));
        return arrived;
    }
    mapped
}

/// The furthest one packet's number can be from the last packet's of the same stream: str0m
/// extends each 16-bit number to the 64-bit one nearest the number before it.
const STREAM_STEP_MAX: u64 = 1 << 15;

/// How many of a section's numbers up to its highest it remembers giving out, as SRTP's replay
/// window does (RFC 3711, section 3.3.2); what is older is not sent.
const SENT_WINDOW: u64 = 1024;

/// Which of a section's last `SENT_WINDOW` numbers it has given out. str0m encrypts a packet
/// under the index its number makes, and two packets under one index give away what keeps them
/// secret and authentic (AES-GCM's authentication key among it), so no number is given out twice.
#[derive(Default)]
struct SentNumbers {
    highest: Option<u64>,
    /// Bit `n % 64` of word `n / 64 % (SENT_WINDOW / 64)` says whether `n` was given out, for
    /// the `n` of the window.
    given: [u64; (SENT_WINDOW / 64) as usize],
}

impl SentNumbers {
    fn place(number: u64) -> (usize, u64) {
        let word = (number / 64 % (SENT_WINDOW / 64)) as usize;
        (word, 1 << (number % 64))
    }

    /// Gives out `number` if it was not given out before and is within the window.
    fn take(&mut self, number: u64) -> bool {
        match self.highest {
            Some(highest) if number <= highest => {
                if highest - number >= SENT_WINDOW {
                    return false;
                }
                let (word, bit) = Self::place(number);
                if self.given[word] & bit != 0 {
                    return false;
                }
                self.given[word] |= bit;
            }
            _ => {
                let cleared = self.highest.map_or(SENT_WINDOW, |highest| number - highest);
                if cleared >= SENT_WINDOW {
                    self.given = Default::default();
                } else {
                    for passed in number - cleared + 1..=number {
                        let (word, bit) = Self::place(passed);
                        self.given[word] &= !bit;
                    }
                }
                let (word, bit) = Self::place(number);
                self.given[word] |= bit;
                self.highest = Some(number);
            }
        }
        true
    }
}

/// How one stretch of a source's sequence numbers becomes a section's.
#[derive(Clone, Copy, Default)]
struct Numbering {
    /// A packet's sequence number less this is its number here.
    base: u64,
    /// The section's number for the stretch's first packet; what would be numbered below it is
    /// from before the stretch began, and not sent.
    first: u64,
}

/// Where a packet falls in a section's numbering.
#[derive(Debug, PartialEq)]
enum Numbered {
    /// A video section starting on a new source, which waits for its keyframe.
    WantsKeyframe,
    /// Not sent: from before the source began here or before a jump in its numbering (a
    /// retransmission of what was never sent on, or a packet reordered behind the first), the
    /// first packet of such a jump, a number the section has given out already, or one older
    /// than `SENT_WINDOW`.
    Stale,
    At {
        sequence: u64,
        timestamp: u32,
    },
}

impl Out {
    /// Numbers `forwarded` for this section: rebased onto where its numbering stands when the
    /// section starts on a new source, so a receiver hears one unbroken stream. Each number is
    /// given out once (`SentNumbers`), the first after a new source one past the section's
    /// highest, and the section's first is 1.
    ///
    /// A packet further from the last than `STREAM_STEP_MAX` was extended across a wrap its
    /// sender never made, as a packet numbered just before a stream's first is under the rollover
    /// counter RFC 3711's estimate gives it. It is not sent, and the numbering is rebased onto
    /// it, so packets that go on from it are numbered on from the highest; packets back where the
    /// stream stood before it take their numbers from before it again, so a retransmission of one
    /// never sent keeps the number its original would have had.
    fn number(&mut self, forwarded: &Forwarded, now: Instant) -> Numbered {
        let audio = self.kind == MediaKind::Audio;
        if self.source != Some(forwarded.key) {
            if !audio && !forwarded.keyframe {
                return Numbered::WantsKeyframe;
            }
            let next = self.sent.highest.map_or(1, |highest| highest + 1);
            self.numbering = Numbering {
                base: forwarded.sequence.wrapping_sub(next),
                first: next,
            };
            let clock = if audio { 48_000 } else { 90_000 };
            let elapsed = self.last_at.map_or(0, |at| {
                (now.duration_since(at).as_micros() * clock / 1_000_000) as u32
            });
            self.ts_offset = self
                .last_ts
                .wrapping_add(elapsed)
                .wrapping_sub(forwarded.timestamp);
            self.source = Some(forwarded.key);
            self.before_jump = None;
        }
        let mut sequence = forwarded.sequence.wrapping_sub(self.numbering.base);
        if let Some(highest) = self.sent.highest {
            let within = |sequence: u64| {
                sequence.wrapping_sub(highest).cast_signed().unsigned_abs() <= STREAM_STEP_MAX
            };
            if !within(sequence) {
                let before = self
                    .before_jump
                    .filter(|numbering| within(forwarded.sequence.wrapping_sub(numbering.base)));
                match before {
                    Some(numbering) => {
                        self.before_jump = None;
                        self.numbering = numbering;
                        sequence = forwarded.sequence.wrapping_sub(numbering.base);
                    }
                    None => {
                        self.before_jump = Some(self.numbering);
                        self.numbering = Numbering {
                            base: forwarded.sequence.wrapping_sub(highest),
                            first: highest + 1,
                        };
                        return Numbered::Stale;
                    }
                }
            }
        }
        if sequence.wrapping_sub(self.numbering.first).cast_signed() < 0
            || !self.sent.take(sequence)
        {
            return Numbered::Stale;
        }
        let timestamp = forwarded.timestamp.wrapping_add(self.ts_offset);
        if self.sent.highest == Some(sequence) {
            self.last_ts = timestamp;
            self.last_at = Some(now);
        }
        Numbered::At {
            sequence,
            timestamp,
        }
    }
}

/// Writes `forwarded` on section `mid` of `conn`, numbered for that section (`Out::number`).
fn send_on(
    out: &mut Out,
    conn: &mut Connection,
    mid: Mid,
    forwarded: &Forwarded,
    now: Instant,
) -> Sent {
    let audio = out.kind == MediaKind::Audio;
    let (out_sequence, out_timestamp) = match out.number(forwarded, now) {
        Numbered::WantsKeyframe => return Sent::WantsKeyframe,
        Numbered::Stale => return Sent::Not,
        Numbered::At {
            sequence,
            timestamp,
        } => (sequence, timestamp),
    };
    let payload_type = forwarded
        .codec
        .and_then(|c| conn.payload_type(c))
        .unwrap_or(forwarded.payload_type);
    let mut write = RtpWrite::new(
        payload_type.into(),
        SeqNo::from(out_sequence),
        out_timestamp,
        forwarded.wallclock,
        forwarded.payload.clone(),
    )
    .marker(forwarded.marker)
    .ext_vals(ExtensionValues {
        audio_level: forwarded.audio_level,
        voice_activity: forwarded.voice_activity,
        ..Default::default()
    })
    .nackable(!audio);
    if matches!(out.content, SectionContent::AudioSlot { .. }) {
        // Names the speaker for a client that reads contributing sources.
        write = write.csrc(&[forwarded.ssrc]);
    }
    if conn.write(mid, write) {
        Sent::Written
    } else {
        Sent::Not
    }
}

/// `Thread::mark`, on the two fields it changes, for a caller that holds others borrowed.
fn mark_in(marked: &mut Vec<bool>, dirty: &mut Vec<usize>, index: usize) {
    if marked.len() <= index {
        marked.resize(index + 1, false);
    }
    if !std::mem::replace(&mut marked[index], true) {
        dirty.push(index);
    }
}

struct Thread {
    config: MediaConfig,
    listeners: Vec<Listener>,
    woken: UnixDatagram,
    commands: mpsc::Receiver<Command>,
    streams: Vec<Option<Stream>>,
    /// Places in `streams` that hold no stream.
    free_streams: Vec<usize>,
    open_streams: usize,
    next_serial: u64,
    /// Unidentified streams in the order they were accepted, by place and serial: the next to
    /// expire, and the one a full thread lets go for a new stream. An entry whose stream has
    /// identified or gone since is passed over.
    unidentified: VecDeque<(usize, u64)>,
    unidentified_from: HashMap<net::Source, usize>,
    /// What `wait` hands `ppoll`, kept from pass to pass.
    pollfds: Vec<libc::pollfd>,
    readiness: StreamReadiness,
    /// `participants.len()`, for the rooms to place new calls by (`Media::assign`).
    counted: Arc<AtomicUsize>,
    /// The streams the last wait found ready, with what it found, so a pass reads and writes
    /// only those: a thread holding thousands of idle streams spends nothing on them.
    ready_streams: Vec<(usize, u64, libc::c_short)>,
    tcp_by_peer: HashMap<SocketAddr, usize>,
    conns: Vec<Option<Connection>>,
    /// The timeout each connection last put on the heap, so an unchanged one is not pushed again.
    queued: Vec<Option<Instant>>,
    reported: Vec<bool>,
    by_addr: HashMap<AddressKey, Pairing>,
    /// The keys of `by_addr` each connection holds, so one removed takes exactly those, and at
    /// most `MAX_ADDRESSES_PER_CONNECTION` of them over UDP.
    paired: Vec<Vec<AddressKey>>,
    /// The TCP streams each connection has taken packets of, by place and serial: those it
    /// closes as it goes, and which it holds at most `net::MAX_TCP_STREAMS_PER_CONNECTION` of.
    tcp_of: Vec<Vec<(usize, u64)>>,
    by_ufrag: HashMap<String, usize>,
    timers: BinaryHeap<Reverse<(Instant, usize)>>,
    participants: HashMap<ParticipantId, Participant>,
    calls: HashMap<CallId, Call>,
    routes: HashMap<SourceKey, Vec<Route>>,
    next_tick: Instant,
    /// Connections written to since they were last polled, each once (`marked`).
    dirty: Vec<usize>,
    marked: Vec<bool>,
    /// Accepts that failed, logged at most once every `FAULT_LOG_EVERY`.
    accept_failures: Seldom,
}

impl Thread {
    fn new(
        config: MediaConfig,
        listeners: Vec<Listener>,
        woken: UnixDatagram,
        commands: mpsc::Receiver<Command>,
        readiness: StreamReadiness,
        counted: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            counted,
            config,
            listeners,
            woken,
            commands,
            streams: Vec::new(),
            free_streams: Vec::new(),
            open_streams: 0,
            next_serial: 0,
            unidentified: VecDeque::new(),
            unidentified_from: HashMap::new(),
            pollfds: Vec::new(),
            readiness,
            ready_streams: Vec::new(),
            tcp_by_peer: HashMap::new(),
            conns: Vec::new(),
            queued: Vec::new(),
            reported: Vec::new(),
            by_addr: HashMap::new(),
            paired: Vec::new(),
            tcp_of: Vec::new(),
            by_ufrag: HashMap::new(),
            timers: BinaryHeap::new(),
            participants: HashMap::new(),
            calls: HashMap::new(),
            routes: HashMap::new(),
            next_tick: Instant::now() + INTERVAL,
            dirty: Vec::new(),
            marked: Vec::new(),
            accept_failures: Seldom::new(FAULT_LOG_EVERY),
        }
    }

    fn run(mut self) {
        let mut buf = vec![0u8; 2048];
        loop {
            let mut wake = [0u8; 64];
            while self.woken.recv(&mut wake).is_ok() {}
            loop {
                match self.commands.try_recv() {
                    Ok(command) => self.command(command),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
            self.receive_udp(&mut buf);
            self.accept_tcp();
            self.receive_tcp();
            let now = Instant::now();
            self.expire(now);
            if now >= self.next_tick {
                self.tick(now);
                self.next_tick = (self.next_tick + INTERVAL).max(now);
            }
            self.flush_dirty();
            self.wait();
        }
    }

    // --- Commands ---------------------------------------------------------------------------

    fn command(&mut self, command: Command) {
        match command {
            Command::Join {
                call,
                participant,
                user,
                events,
            } => self.join(call, participant, user, events),
            Command::Leave { participant } => self.leave(participant),
            Command::Send {
                participant,
                source,
                external,
            } => self.send(participant, source, external),
            Command::StopSending {
                participant,
                source,
            } => self.stop_sending(participant, source),
            Command::Answer {
                participant,
                connection,
                revision,
                sdp,
            } => self.answer(participant, connection, revision, &sdp),
            Command::Watch { participant, video } => {
                let Some(p) = self.participants.get_mut(&participant) else {
                    return;
                };
                p.watch = video;
                p.watch.truncate(self.config.max_watched_video);
                self.settle(participant);
            }
            Command::Silence {
                participant,
                voices,
                shares,
            } => {
                let Some(p) = self.participants.get_mut(&participant) else {
                    return;
                };
                p.silenced_voices = voices.into_iter().collect();
                p.silenced_shares = shares.into_iter().collect();
                let call = p.call;
                self.assign_slots(call);
                self.settle(participant);
            }
            Command::SetReceiving {
                participant,
                mid,
                receiving,
            } => {
                let Some(p) = self.participants.get_mut(&participant) else {
                    return;
                };
                if let Some(out) = p.outs.get_mut(&Mid::from(mid.as_str())) {
                    if receiving && !out.receiving {
                        // Resumed video waits for a keyframe; resumed audio rebases.
                        out.source = None;
                    }
                    out.receiving = receiving;
                }
            }
            Command::SetSourcePaused {
                participant,
                source,
                paused,
            } => self.set_paused(participant, source, paused),
            Command::SetDeafened {
                participant,
                deafened,
            } => {
                if let Some(p) = self.participants.get_mut(&participant) {
                    p.deafened = deafened;
                    for out in p.outs.values_mut() {
                        out.source = None;
                    }
                }
            }
            Command::SetHeld { participant, held } => {
                if let Some(p) = self.participants.get_mut(&participant) {
                    p.on_hold = held;
                    // What it receives starts over: video waits for a keyframe, audio rebases.
                    for out in p.outs.values_mut() {
                        out.source = None;
                        out.held.clear();
                    }
                }
            }
            Command::RestartIce {
                participant,
                connection,
            } => {
                let Some(index) = self
                    .participants
                    .get(&participant)
                    .and_then(|p| p.conn_of(connection))
                else {
                    return;
                };
                if let Some(conn) = self.conns[index].as_mut() {
                    conn.restart_ice = true;
                }
                self.settle(participant);
            }
            Command::Restate { participant } => self.restate(participant),
            Command::Census { reply } => {
                let _ = reply.send(self.census());
            }
        }
    }

    fn census(&self) -> Census {
        Census {
            calls: self.calls.len(),
            participants: self.participants.len(),
            connections: self.conns.iter().flatten().count(),
            sections: self.conns.iter().flatten().map(|c| c.sections.len()).sum(),
            addresses: self.by_addr.len(),
            tcp_streams: self.open_streams,
            unidentified_tcp_streams: self.unidentified_from.values().sum(),
            allocated_bytes: thread_allocated_bytes(),
        }
    }

    fn candidates(&self) -> Vec<str0m::Candidate> {
        self.listeners
            .iter()
            .flat_map(Listener::candidates)
            .collect()
    }

    /// Makes a connection for `participant` and gives its index, or `None`, recording nothing,
    /// when str0m cannot make one.
    fn add_connection(
        &mut self,
        participant: ParticipantId,
        kind: ConnectionKind,
    ) -> Option<usize> {
        let Some(conn) = Connection::new(participant, kind, &self.candidates()) else {
            tracing::error!(
                participant = participant.0,
                "str0m panicked making a connection; failing it"
            );
            return None;
        };
        let index = match self.conns.iter().position(Option::is_none) {
            Some(free) => free,
            None => {
                self.conns.push(None);
                self.queued.push(None);
                self.reported.push(false);
                self.paired.push(Vec::new());
                self.tcp_of.push(Vec::new());
                self.conns.len() - 1
            }
        };
        self.by_ufrag.insert(conn.ufrag.clone(), index);
        self.conns[index] = Some(conn);
        self.queued[index] = None;
        self.reported[index] = false;
        Some(index)
    }

    fn remove_connection(&mut self, index: usize) {
        if let Some(conn) = self.conns[index].take() {
            self.by_ufrag.remove(&conn.ufrag);
        }
        for key in std::mem::take(&mut self.paired[index]) {
            if self.by_addr.get(&key).is_some_and(|p| p.conn == index) {
                self.by_addr.remove(&key);
            }
        }
        for (place, serial) in std::mem::take(&mut self.tcp_of[index]) {
            self.drop_stream_of(place, serial);
        }
        self.queued[index] = None;
    }

    fn join(&mut self, call: CallId, participant: ParticipantId, user: Uuid, events: Events) {
        if self.participants.contains_key(&participant) {
            return;
        }
        let Some(conn) = self.add_connection(participant, ConnectionKind::Call) else {
            // Seated nowhere: the count `Media::assign` raised for it comes back down.
            self.counted
                .store(self.participants.len(), Ordering::Relaxed);
            let _ = events.send(Event::Failed {
                participant,
                connection: ConnectionKind::Call,
                reason: Failure::Internal,
            });
            return;
        };
        self.participants.insert(
            participant,
            Participant {
                call,
                user,
                events,
                conn,
                capture: None,
                sending: HashMap::new(),
                watch: Vec::new(),
                outs: HashMap::new(),
                // One slot from the start: a connection needs a section to connect at all.
                slots: vec![None; usize::from(self.config.audio_slots.min(1))],
                deafened: false,
                on_hold: false,
                speaking: false,
                routed: Vec::new(),
                silenced_voices: HashSet::new(),
                silenced_shares: HashSet::new(),
                clock: None,
            },
        );
        self.counted
            .store(self.participants.len(), Ordering::Relaxed);
        let entry = self.calls.entry(call).or_default();
        entry.participants.push(participant);
        entry.by_user.insert(user, participant);
        self.settle(participant);
        self.assign_slots(call);
    }

    fn leave(&mut self, participant: ParticipantId) {
        let Some(p) = self.participants.remove(&participant) else {
            return;
        };
        self.counted
            .store(self.participants.len(), Ordering::Relaxed);
        self.remove_connection(p.conn);
        if let Some(capture) = p.capture {
            self.remove_connection(capture);
        }
        for source in SOURCES {
            self.routes.remove(&(participant, source));
        }
        for key in &p.routed {
            if let Some(routes) = self.routes.get_mut(key) {
                routes.retain(|r| r.receiver != participant);
            }
        }
        let Some(call) = self.calls.get_mut(&p.call) else {
            return;
        };
        call.participants.retain(|other| *other != participant);
        if call.by_user.get(&p.user) == Some(&participant) {
            call.by_user.remove(&p.user);
        }
        if call.participants.is_empty() {
            self.calls.remove(&p.call);
            return;
        }
        let others = call.participants.clone();
        for other in others {
            self.settle(other);
        }
        self.assign_slots(p.call);
    }

    fn send(&mut self, participant: ParticipantId, source: MediaSource, external: bool) {
        let Some(p) = self.participants.get_mut(&participant) else {
            return;
        };
        if p.sending.contains_key(&source) {
            return;
        }
        p.sending.insert(
            source,
            Sending {
                external,
                paused: false,
                live: false,
                ssrc: None,
                reports: SenderClock::new(match source.kind() {
                    MediaKind::Audio => 48_000,
                    MediaKind::Video => 90_000,
                }),
                levels: Levels::default(),
                last_keyframe_request: None,
            },
        );
        if external && p.capture.is_none() {
            let capture = self.add_connection(participant, ConnectionKind::Capture);
            if let Some(p) = self.participants.get_mut(&participant) {
                match capture {
                    Some(capture) => p.capture = Some(capture),
                    None => p.tell(Event::Failed {
                        participant,
                        connection: ConnectionKind::Capture,
                        reason: Failure::Internal,
                    }),
                }
            }
        }
        self.sources_changed(participant, source);
    }

    fn stop_sending(&mut self, participant: ParticipantId, source: MediaSource) {
        let Some(p) = self.participants.get_mut(&participant) else {
            return;
        };
        if p.sending.remove(&source).is_none() {
            return;
        }
        let silenced = p.speaking && !p.sending.values().any(|s| s.levels.speaking());
        if silenced {
            p.speaking = false;
            p.tell(Event::Speaking {
                participant,
                speaking: false,
            });
        }
        self.routes.remove(&(participant, source));
        // The capture connection goes with the last source the helper sends.
        if let Some(p) = self.participants.get_mut(&participant)
            && !p.sending.values().any(|s| s.external)
            && let Some(capture) = p.capture.take()
        {
            self.remove_connection(capture);
        }
        self.sources_changed(participant, source);
    }

    fn restate(&mut self, participant: ParticipantId) {
        let Some(p) = self.participants.get(&participant) else {
            return;
        };
        for index in [Some(p.conn), p.capture].into_iter().flatten() {
            let Some(conn) = self.conns[index].as_ref() else {
                continue;
            };
            let sections = conn.sections_for_client();
            p.tell(match &conn.offered_sdp {
                Some(sdp) => Event::Offer {
                    participant,
                    connection: conn.kind,
                    revision: conn.revision,
                    sdp: sdp.clone(),
                    sections,
                },
                None => Event::Sections {
                    participant,
                    connection: conn.kind,
                    sections,
                },
            });
        }
    }

    /// After a participant starts or stops sending `source`: its own connections, everyone who
    /// could watch it, and the slots when it is a microphone.
    fn sources_changed(&mut self, participant: ParticipantId, source: MediaSource) {
        self.settle(participant);
        let Some(call) = self.participants.get(&participant).map(|p| p.call) else {
            return;
        };
        if source.kind() == MediaKind::Video || source == MediaSource::ScreenAudio {
            let others = self
                .calls
                .get(&call)
                .map(|c| c.participants.clone())
                .unwrap_or_default();
            for other in others.into_iter().filter(|o| *o != participant) {
                self.settle(other);
            }
        }
        if source == MediaSource::Microphone {
            self.assign_slots(call);
        }
    }

    fn set_paused(&mut self, participant: ParticipantId, source: MediaSource, paused: bool) {
        let Some(p) = self.participants.get_mut(&participant) else {
            return;
        };
        let Some(sending) = p.sending.get_mut(&source) else {
            return;
        };
        if sending.paused == paused {
            return;
        }
        sending.paused = paused;
        if paused {
            sending.levels.silence();
            if p.speaking && !p.sending.values().any(|s| s.levels.speaking()) {
                p.speaking = false;
                p.tell(Event::Speaking {
                    participant,
                    speaking: false,
                });
            }
        }
        // Whoever receives it starts over: video waits for a keyframe, audio rebases.
        let routes = self
            .routes
            .get(&(participant, source))
            .cloned()
            .unwrap_or_default();
        for route in routes {
            if let Some(out) = self
                .participants
                .get_mut(&route.receiver)
                .and_then(|r| r.outs.get_mut(&route.mid))
            {
                out.source = None;
            }
        }
        if !paused && source.kind() == MediaKind::Video {
            self.request_keyframe((participant, source), KeyframeRequestKind::Pli);
        }
        // A microphone paused or resumed changes who is loudest now, not at the next interval.
        if source == MediaSource::Microphone
            && let Some(call) = self.participants.get(&participant).map(|p| p.call)
        {
            self.assign_slots(call);
        }
    }

    fn answer(
        &mut self,
        participant: ParticipantId,
        connection: ConnectionKind,
        revision: u64,
        sdp: &str,
    ) {
        let Some(index) = self
            .participants
            .get(&participant)
            .and_then(|p| p.conn_of(connection))
        else {
            return;
        };
        let Some(conn) = self.conns[index].as_mut() else {
            return;
        };
        if let Err(reason) = conn.accept_answer(revision, sdp) {
            if let Some(p) = self.participants.get(&participant) {
                p.tell(Event::Failed {
                    participant,
                    connection,
                    reason,
                });
            }
            return;
        }
        self.mark(index);
        // What its sections held for the offer goes on, then changes made meanwhile go out.
        self.release_held(participant);
        self.settle(participant);
    }

    // --- Negotiation ------------------------------------------------------------------------

    /// The sections a participant's call connection and capture connection should hold.
    fn wanted(&self, participant: ParticipantId) -> (Wanted, Wanted) {
        let Some(p) = self.participants.get(&participant) else {
            return (Vec::new(), Vec::new());
        };
        let mut call = Vec::new();
        let mut capture = Vec::new();
        let members = self.calls.get(&p.call);
        let owner_of = |user: &Uuid| {
            members
                .and_then(|c| c.by_user.get(user))
                .and_then(|id| self.participants.get(id))
        };
        let watched_camera = |user: Uuid| {
            p.watch.contains(&(user, MediaSource::Camera))
                && owner_of(&user).is_some_and(|o| o.sending.contains_key(&MediaSource::Camera))
        };
        let offered = self.conns[p.conn].as_ref();
        let stream_now = |slot: u8| {
            offered?
                .sections
                .iter()
                .find(|s| s.content == SectionContent::AudioSlot { slot })?
                .stream
                .clone()
        };
        for (slot, occupant) in p.slots.iter().enumerate() {
            let slot = slot as u8;
            // A watched camera's stream holds its owner's slot, so their voice plays in sync
            // with it, and a slot moved there for a camera no longer watched stays while its
            // occupant does; every other slot is in a stream of its own, and changes occupant
            // with only `Event::Slots`.
            let occupant = occupant.and_then(|id| self.participants.get(&id).map(|o| o.user));
            let stream = match occupant {
                Some(user)
                    if watched_camera(user)
                        || stream_now(slot).as_deref() == Some(camera_stream(user).as_str()) =>
                {
                    camera_stream(user)
                }
                Some(_) | None => slot_stream(slot),
            };
            call.push(Want {
                kind: MediaKind::Audio,
                content: SectionContent::AudioSlot { slot },
                stream: Some(stream),
            });
        }
        for source in SOURCES {
            if let Some(sending) = p.sending.get(&source) {
                let wanted = Want {
                    kind: source.kind(),
                    content: SectionContent::Sending { source },
                    stream: None,
                };
                if sending.external {
                    capture.push(wanted);
                } else {
                    call.push(wanted);
                }
            }
        }
        for &(user, source) in &p.watch {
            let Some(owner) = owner_of(&user) else {
                continue;
            };
            if !owner.sending.contains_key(&source) || source.kind() != MediaKind::Video {
                continue;
            }
            let stream = match source {
                MediaSource::Screen => share_stream(user),
                _ => camera_stream(user),
            };
            call.push(Want {
                kind: MediaKind::Video,
                content: SectionContent::Video { user, source },
                stream: Some(stream.clone()),
            });
            // A sharer watching its own share (the preview of one sent from outside the
            // browser) is not sent its sound back, nor one who silenced it.
            if source == MediaSource::Screen
                && user != p.user
                && !p.silenced_shares.contains(&user)
                && owner.sending.contains_key(&MediaSource::ScreenAudio)
            {
                call.push(Want {
                    kind: MediaKind::Audio,
                    content: SectionContent::ShareAudio { user },
                    stream: Some(stream),
                });
            }
        }
        (call, capture)
    }

    /// Offers whatever a participant's connections lack, where no offer is outstanding, and
    /// brings its outs and routes in line with the sections offered.
    fn settle(&mut self, participant: ParticipantId) {
        let (call_wanted, capture_wanted) = self.wanted(participant);
        let Some((conn, capture)) = self
            .participants
            .get(&participant)
            .map(|p| (p.conn, p.capture))
        else {
            return;
        };
        let now = Instant::now();
        for (index, wanted, kind) in [
            (Some(conn), call_wanted, ConnectionKind::Call),
            (capture, capture_wanted, ConnectionKind::Capture),
        ] {
            let Some(index) = index else { continue };
            let Some(connection) = self.conns[index].as_mut() else {
                continue;
            };
            let ufrag = connection.ufrag.clone();
            let Some((revision, sdp)) = connection.negotiate(&wanted, now) else {
                continue;
            };
            if connection.ufrag != ufrag {
                // An ICE restart: the client's checks now name the new fragment.
                self.by_ufrag.remove(&ufrag);
                self.by_ufrag.insert(connection.ufrag.clone(), index);
            }
            let sections = connection.sections_for_client();
            let offered: Vec<(Mid, MediaKind, SectionContent)> = connection
                .sections
                .iter()
                .filter(|s| !s.idle)
                .map(|s| (s.mid, s.kind, s.content.clone()))
                .collect();
            let idle: Vec<Mid> = connection
                .sections
                .iter()
                .filter(|s| s.idle)
                .map(|s| s.mid)
                .collect();
            let restarted = connection.restarted.clone();
            let Some(p) = self.participants.get_mut(&participant) else {
                return;
            };
            if kind == ConnectionKind::Call {
                p.outs.retain(|mid, _| {
                    idle.contains(mid) || offered.iter().any(|(m, _, _)| m == mid)
                });
                for (mid, out) in &mut p.outs {
                    if idle.contains(mid) {
                        out.idle = true;
                        out.source = None;
                        out.held.clear();
                    }
                }
                for (mid, kind, content) in offered {
                    if matches!(content, SectionContent::Sending { .. }) {
                        continue;
                    }
                    // A section given other content or another stream starts over, keeping its
                    // numbering, once this offer is answered.
                    let out = p.outs.entry(mid).or_insert(Out {
                        content: content.clone(),
                        kind,
                        source: None,
                        numbering: Numbering::default(),
                        before_jump: None,
                        sent: SentNumbers::default(),
                        ts_offset: 0,
                        last_ts: 0,
                        last_at: None,
                        receiving: true,
                        revision,
                        held: VecDeque::new(),
                        idle: false,
                    });
                    if restarted.contains(&mid) {
                        out.content = content;
                        out.source = None;
                        out.revision = revision;
                        out.held.clear();
                        out.idle = false;
                    }
                }
            }
            p.tell(Event::Offer {
                participant,
                connection: kind,
                revision,
                sdp,
                sections,
            });
            self.mark(index);
        }
        self.rebuild_routes(participant);
    }

    /// Where every section `receiver` is sent takes its packets from, anew.
    fn rebuild_routes(&mut self, receiver: ParticipantId) {
        let Some(p) = self.participants.get_mut(&receiver) else {
            return;
        };
        for key in std::mem::take(&mut p.routed) {
            if let Some(routes) = self.routes.get_mut(&key) {
                routes.retain(|r| r.receiver != receiver);
            }
        }
        let Some(p) = self.participants.get(&receiver) else {
            return;
        };
        let members = self.calls.get(&p.call);
        let owner = |user: &Uuid| members.and_then(|c| c.by_user.get(user)).copied();
        let mut routed = Vec::new();
        for (mid, out) in p.outs.iter().filter(|(_, out)| !out.idle) {
            let source = match &out.content {
                SectionContent::AudioSlot { slot } => p
                    .slots
                    .get(usize::from(*slot))
                    .copied()
                    .flatten()
                    .map(|o| (o, MediaSource::Microphone)),
                SectionContent::Video { user, source } => owner(user).map(|o| (o, *source)),
                SectionContent::ShareAudio { user } => {
                    owner(user).map(|o| (o, MediaSource::ScreenAudio))
                }
                SectionContent::Sending { .. } => None,
            };
            if let Some(key) = source {
                routed.push((key, *mid));
            }
        }
        for (key, mid) in &routed {
            self.routes.entry(*key).or_default().push(Route {
                receiver,
                mid: *mid,
            });
        }
        if let Some(p) = self.participants.get_mut(&receiver) {
            p.routed = routed.into_iter().map(|(key, _)| key).collect();
        }
    }

    // --- Slots and speaking -----------------------------------------------------------------

    /// Fills each participant's audio slots: everyone else's microphone while they fit, else the
    /// most recently loud of those not muted, leaving out those it silenced. An occupant stays in
    /// its slot while it is among those chosen, so a slot changes speaker only to make room.
    ///
    /// A participant has as many slots as there are other microphones it hears, up to
    /// `audio_slots`, and never fewer than it had or than one: each section costs its connection
    /// on every poll whether or not it carries anything, so a call of six holds five. A new
    /// occupant is told of (`Event::Slots`) before anything of theirs is sent on the slot. A slot
    /// in a stream of its own carries them at once; one that must move into the stream of their
    /// watched camera, or out of a camera's stream into its own (`wanted`), does so by offer, and
    /// carries nothing of theirs until that offer is answered (what comes meanwhile is held).
    fn assign_slots(&mut self, call: CallId) {
        let Some(members) = self.calls.get(&call).map(|c| c.participants.clone()) else {
            return;
        };
        let slots = usize::from(self.config.audio_slots);
        let mut ranked: Vec<(usize, ParticipantId, bool, bool, Option<Instant>)> = members
            .iter()
            .enumerate()
            .filter_map(|(order, id)| {
                let mic = self
                    .participants
                    .get(id)?
                    .sending
                    .get(&MediaSource::Microphone)?;
                Some((
                    order,
                    *id,
                    !mic.paused,
                    mic.levels.speaking(),
                    mic.levels.last_spoke,
                ))
            })
            .collect();
        // A muted microphone, which sends nothing, last; then speaking now, the most recently
        // loud, and who joined first.
        ranked.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then(b.3.cmp(&a.3))
                .then(b.4.cmp(&a.4))
                .then(a.0.cmp(&b.0))
        });
        let users: HashMap<ParticipantId, Uuid> = members
            .iter()
            .filter_map(|id| Some((*id, self.participants.get(id)?.user)))
            .collect();
        for receiver in members {
            let silenced = self
                .participants
                .get(&receiver)
                .map(|p| p.silenced_voices.clone())
                .unwrap_or_default();
            let chosen: Vec<ParticipantId> = ranked
                .iter()
                .map(|(_, id, _, _, _)| *id)
                .filter(|id| *id != receiver)
                .filter(|id| users.get(id).is_none_or(|user| !silenced.contains(user)))
                .take(slots)
                .collect();
            let Some(p) = self.participants.get_mut(&receiver) else {
                continue;
            };
            let mut next = p.slots.clone();
            let grew = next.len() < chosen.len();
            if grew {
                next.resize(chosen.len(), None);
            }
            for occupant in next.iter_mut() {
                if occupant.is_some_and(|o| !chosen.contains(&o)) {
                    *occupant = None;
                }
            }
            for id in &chosen {
                if next.contains(&Some(*id)) {
                    continue;
                }
                if let Some(free) = next.iter_mut().find(|o| o.is_none()) {
                    *free = Some(*id);
                }
            }
            if next == p.slots {
                continue;
            }
            let mut assignments = Vec::new();
            for (slot, new) in next.iter().enumerate() {
                let old = p.slots.get(slot).copied().flatten();
                if old != *new || slot >= p.slots.len() {
                    assignments.push(SlotAssignment {
                        slot: slot as u8,
                        user: new.and_then(|id| users.get(&id).copied()),
                    });
                }
            }
            let Some(p) = self.participants.get_mut(&receiver) else {
                continue;
            };
            p.slots = next;
            for out in p.outs.values_mut() {
                if let SectionContent::AudioSlot { slot } = out.content
                    && assignments.iter().any(|a| a.slot == slot)
                {
                    // Starts over on the new occupant, rebased; what was held is the last one's.
                    out.source = None;
                    out.held.clear();
                }
            }
            p.tell(Event::Slots {
                participant: receiver,
                assignments,
            });
            // Routes the slots to their occupants, offering any that move stream.
            self.settle(receiver);
        }
    }

    fn tick(&mut self, now: Instant) {
        let mut contested = Vec::new();
        for (id, p) in self.participants.iter_mut() {
            let mut changed = false;
            for sending in p.sending.values_mut() {
                changed |= sending.levels.close_interval(now).is_some();
            }
            let speaking = p.sending.values().any(|s| s.levels.speaking());
            if changed && speaking != p.speaking {
                p.speaking = speaking;
                p.tell(Event::Speaking {
                    participant: *id,
                    speaking,
                });
            }
            if changed && !contested.contains(&p.call) {
                contested.push(p.call);
            }
        }
        let slots = usize::from(self.config.audio_slots);
        for call in contested {
            // While everyone fits, slots move only as people come and go.
            let microphones = self.calls.get(&call).map_or(0, |c| {
                c.participants
                    .iter()
                    .filter(|id| {
                        self.participants
                            .get(id)
                            .is_some_and(|p| p.sending.contains_key(&MediaSource::Microphone))
                    })
                    .count()
            });
            if microphones > slots {
                self.assign_slots(call);
            }
        }
        for index in 0..self.conns.len() {
            let Some(conn) = self.conns[index].as_mut() else {
                continue;
            };
            if conn
                .offered_at
                .is_some_and(|at| now.duration_since(at) > ANSWER_TIMEOUT)
            {
                conn.offered_at = None;
                conn.failed.get_or_insert(Failure::AnswerTimedOut);
                self.report(index);
            } else if !conn.connected && now.duration_since(conn.created_at) > CONNECT_TIMEOUT {
                conn.failed.get_or_insert(Failure::NeverConnected);
                self.report(index);
            }
        }
        let limit = Duration::from_secs(net::TCP_UNIDENTIFIED_SECONDS);
        while let Some(&(index, serial)) = self.unidentified.front() {
            match self.unidentified_stream(index, serial) {
                Some(stream) if now.duration_since(stream.accepted_at) <= limit => break,
                Some(_) => {
                    self.unidentified.pop_front();
                    self.drop_stream(index);
                }
                None => {
                    self.unidentified.pop_front();
                }
            }
        }
    }

    // --- Sockets ----------------------------------------------------------------------------

    fn receive_udp(&mut self, buf: &mut [u8]) {
        for listener in 0..self.listeners.len() {
            for _ in 0..UDP_DATAGRAMS_PER_PASS {
                let (n, peer) = match self.listeners[listener].udp.recv_from(buf) {
                    Ok(read) => read,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => {
                        tracing::warn!("media UDP: {e}");
                        break;
                    }
                };
                let local = self.listeners[listener].udp_local;
                self.dispatch(Protocol::Udp, local, peer, &buf[..n]);
            }
        }
    }

    fn accept_tcp(&mut self) {
        let now = Instant::now();
        for listener in 0..self.listeners.len() {
            if self.listeners[listener]
                .accept_backoff
                .paused_until(now)
                .is_some()
            {
                continue;
            }
            loop {
                let (stream, peer) = match self.listeners[listener].tcp.accept() {
                    Ok(accepted) => {
                        self.listeners[listener].accept_backoff.accepted();
                        accepted
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => {
                        // Out of file descriptors, most likely: the listener stays ready, and
                        // accepting again at once would take the thread from its calls.
                        self.listeners[listener].accept_backoff.failed(now);
                        if let Some(failed) = self.accept_failures.count() {
                            tracing::warn!(
                                "media TCP accept: {e} ({failed} failed since last logged)"
                            );
                        }
                        break;
                    }
                };
                // Dropping a stream refused closes it.
                let source = net::Source::of(peer);
                if self.unidentified_from.get(&source).copied().unwrap_or(0)
                    >= net::MAX_UNIDENTIFIED_PER_SOURCE
                {
                    continue;
                }
                if self.open_streams >= net::MAX_TCP_STREAMS && !self.evict_unidentified() {
                    continue;
                }
                let Ok(stream) = Stream::new(stream, peer, listener, self.next_serial) else {
                    continue;
                };
                self.next_serial += 1;
                let serial = stream.serial;
                let index = self.free_streams.pop().unwrap_or_else(|| {
                    self.streams.push(None);
                    self.streams.len() - 1
                });
                if let Err(e) = self.readiness.add(&stream, index) {
                    tracing::warn!("media TCP stream not watched: {e}");
                    self.free_streams.push(index);
                    continue;
                }
                self.streams[index] = Some(stream);
                self.open_streams += 1;
                self.tcp_by_peer.insert(peer, index);
                *self.unidentified_from.entry(source).or_default() += 1;
                self.unidentified.push_back((index, serial));
                // Entries of streams that identified or went wait their turn at the front;
                // past this many they are swept out, so the queue stays within a bound.
                if self.unidentified.len() > 2 * net::MAX_TCP_STREAMS {
                    let streams = &self.streams;
                    self.unidentified.retain(|&(index, serial)| {
                        streams[index]
                            .as_ref()
                            .is_some_and(|s| s.serial == serial && s.connection.is_none())
                    });
                }
            }
        }
    }

    /// The stream at `index`, if it is still the unidentified one of `serial`.
    fn unidentified_stream(&self, index: usize, serial: u64) -> Option<&Stream> {
        self.streams
            .get(index)?
            .as_ref()
            .filter(|s| s.serial == serial && s.connection.is_none())
    }

    /// Lets the oldest unidentified stream go, for a full thread to take a new one; `false`
    /// when every stream has identified.
    fn evict_unidentified(&mut self) -> bool {
        while let Some((index, serial)) = self.unidentified.pop_front() {
            if self.unidentified_stream(index, serial).is_some() {
                self.drop_stream(index);
                return true;
            }
        }
        false
    }

    /// Reads and writes the streams the last wait found ready, and only those.
    fn receive_tcp(&mut self) {
        for (index, serial, revents) in std::mem::take(&mut self.ready_streams) {
            let Some(stream) = self.streams[index].as_mut().filter(|s| s.serial == serial) else {
                continue;
            };
            if revents & libc::POLLOUT != 0 && stream.flush().is_err() {
                self.drop_stream(index);
                continue;
            }
            if revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 {
                continue;
            }
            let mut packets = Vec::new();
            let result = stream.receive(&mut |packet| packets.push(packet.to_vec()));
            let (peer, local) = (stream.peer, self.listeners[stream.listener].tcp_local);
            for packet in packets {
                if let Some(conn) = self.dispatch(Protocol::Tcp, local, peer, &packet) {
                    self.taken(index, serial, conn);
                }
            }
            if result.is_err() {
                self.drop_stream_of(index, serial);
            }
        }
    }

    /// Connection `conn` took one of the stream's packets. Its first makes the stream the
    /// connection's, no longer counted against its source, and past the connection's share
    /// closes the one of its streams whose packet it took longest ago.
    fn taken(&mut self, index: usize, serial: u64, conn: usize) {
        let Some(stream) = self.streams[index].as_mut().filter(|s| s.serial == serial) else {
            return;
        };
        stream.last_taken = Instant::now();
        match stream.connection {
            Some(_) => return,
            None => stream.connection = Some(conn),
        }
        let source = net::Source::of(stream.peer);
        self.forget_unidentified(source);
        self.tcp_of[conn].push((index, serial));
        if self.tcp_of[conn].len() > net::MAX_TCP_STREAMS_PER_CONNECTION {
            let streams = &self.streams;
            let idlest = self.tcp_of[conn]
                .iter()
                .copied()
                .min_by_key(|&(place, _)| streams[place].as_ref().map(|s| s.last_taken));
            if let Some((place, serial)) = idlest {
                self.drop_stream_of(place, serial);
            }
        }
    }

    fn forget_unidentified(&mut self, source: net::Source) {
        if let Some(count) = self.unidentified_from.get_mut(&source) {
            *count -= 1;
            if *count == 0 {
                self.unidentified_from.remove(&source);
            }
        }
    }

    /// Closes the stream at `index` if it is still the one of `serial`.
    fn drop_stream_of(&mut self, index: usize, serial: u64) {
        if self.streams[index]
            .as_ref()
            .is_some_and(|s| s.serial == serial)
        {
            self.drop_stream(index);
        }
    }

    /// Closes the stream at `index`, which takes it out of `readiness` too.
    fn drop_stream(&mut self, index: usize) {
        if let Some(stream) = self.streams[index].take() {
            self.open_streams -= 1;
            self.free_streams.push(index);
            match stream.connection {
                Some(conn) => self.tcp_of[conn].retain(|&held| held != (index, stream.serial)),
                None => self.forget_unidentified(net::Source::of(stream.peer)),
            }
            self.tcp_by_peer.remove(&stream.peer);
            self.by_addr.remove(&(
                Protocol::Tcp,
                self.listeners[stream.listener].tcp_local,
                stream.peer,
            ));
        }
    }

    /// Gives one packet to the connection it is for; the connection that took it, if one did.
    fn dispatch(
        &mut self,
        proto: Protocol,
        local: SocketAddr,
        peer: SocketAddr,
        packet: &[u8],
    ) -> Option<usize> {
        let now = Instant::now();
        // str0m parses a STUN message whole here, before any connection is known to be its, and
        // anyone may send one: a panic in the parse drops the datagram, not the thread.
        let contents = match quietly(&PARSE_PANICS, || DatagramRecv::try_from(packet)) {
            Some(Ok(contents)) => contents,
            Some(Err(_)) | None => return None,
        };
        let input = Input::Receive(
            now,
            Receive {
                proto,
                source: peer,
                destination: local,
                contents,
            },
        );
        let key = (proto, local, peer);
        let index = match self.by_addr.get_mut(&key) {
            Some(pairing) => {
                pairing.used = now;
                pairing.conn
            }
            None => {
                let &index = net::stun_local_ufrag(packet).and_then(|u| self.by_ufrag.get(u))?;
                if !self.conns[index]
                    .as_mut()
                    .is_some_and(|c| c.accepts(&input))
                {
                    return None;
                }
                self.by_addr.insert(
                    key,
                    Pairing {
                        conn: index,
                        used: now,
                    },
                );
                // Keys since forgotten (a stream closed) go as one is added.
                let by_addr = &mut self.by_addr;
                let paired = &mut self.paired[index];
                paired.retain(|key| by_addr.get(key).is_some_and(|p| p.conn == index));
                paired.push(key);
                if let Some(at) = address_to_forget(paired, |key| by_addr.get(key).map(|p| p.used))
                {
                    by_addr.remove(&paired.swap_remove(at));
                }
                index
            }
        };
        let Some(conn) = self.conns[index].as_mut() else {
            self.by_addr.remove(&key);
            return None;
        };
        conn.handle_input(input);
        // str0m is polled after each input: what an input gives (a received packet) is lost if
        // another input comes before the poll.
        self.process(index);
        Some(index)
    }

    /// Sends one of str0m's transmissions out of the socket or stream it names.
    fn transmit(
        listeners: &[Listener],
        streams: &mut [Option<Stream>],
        tcp: &HashMap<SocketAddr, usize>,
        t: Transmit,
    ) {
        match t.proto {
            Protocol::Udp => {
                if let Some(listener) = listeners.iter().find(|l| l.udp_local == t.source) {
                    let _ = listener.udp.send_to(&t.contents, t.destination);
                }
            }
            Protocol::Tcp => {
                if let Some(stream) = tcp.get(&t.destination).and_then(|&i| streams[i].as_mut()) {
                    // A stream whose client cannot keep up is closed on its next read.
                    let _ = stream.send(&t.contents);
                }
            }
            Protocol::SslTcp | Protocol::Tls => {}
        }
    }

    fn expire(&mut self, now: Instant) {
        while let Some(&Reverse((at, index))) = self.timers.peek() {
            if at > now {
                break;
            }
            self.timers.pop();
            if self.queued.get(index).copied().flatten() != Some(at) {
                continue;
            }
            self.queued[index] = None;
            if let Some(conn) = self.conns[index].as_mut() {
                conn.handle_input(Input::Timeout(now));
                self.mark(index);
            }
        }
    }

    fn wait(&mut self) {
        let now = Instant::now();
        let fds = &mut self.pollfds;
        fds.clear();
        fds.push(libc::pollfd {
            fd: self.woken.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        let resumes = watch_listeners(&self.listeners, now, fds);
        let next = self
            .timers
            .peek()
            .map(|Reverse((at, _))| *at)
            .unwrap_or(now + MAX_SLEEP)
            .min(self.next_tick)
            .min(now + MAX_SLEEP)
            .min(resumes.unwrap_or(now + MAX_SLEEP));
        let first_stream = fds.len();
        self.readiness.poll_fds(&self.streams, fds);
        sleep_on(fds, next.saturating_duration_since(now));
        self.readiness
            .ready(&self.streams, &fds[first_stream..], &mut self.ready_streams);
    }

    // --- Connections ------------------------------------------------------------------------

    /// Polls connection `index` and acts on what it gave.
    fn process(&mut self, index: usize) {
        let events = {
            let Some(conn) = self.conns[index].as_mut() else {
                return;
            };
            let (listeners, streams, tcp) = (&self.listeners, &mut self.streams, &self.tcp_by_peer);
            let events = conn.poll(&mut |t| Self::transmit(listeners, streams, tcp, t));
            if self.queued[index] != Some(conn.timeout) {
                self.queued[index] = Some(conn.timeout);
                self.timers.push(Reverse((conn.timeout, index)));
            }
            events
        };
        for event in events {
            match event {
                RtcEvent::Connected => {
                    if let Some(conn) = self.conns[index].as_ref()
                        && let Some(p) = self.participants.get(&conn.participant)
                    {
                        p.tell(Event::Connected {
                            participant: conn.participant,
                            connection: conn.kind,
                        });
                    }
                }
                RtcEvent::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                    // A client that moved network answers an ICE restart and goes on.
                    let Some(conn) = self.conns[index].as_mut() else {
                        continue;
                    };
                    conn.restart_ice = true;
                    let participant = conn.participant;
                    self.settle(participant);
                }
                RtcEvent::RtpPacket(packet) => self.forward(index, packet),
                RtcEvent::KeyframeRequest(request) => {
                    self.keyframe_requested(index, request.mid, request.kind)
                }
                _ => {}
            }
        }
        self.report(index);
    }

    /// Tells a connection's participant it failed, once.
    fn report(&mut self, index: usize) {
        let Some(conn) = self.conns[index].as_ref() else {
            return;
        };
        let Some(reason) = conn.failed else {
            return;
        };
        if std::mem::replace(&mut self.reported[index], true) {
            return;
        }
        if let Some(p) = self.participants.get(&conn.participant) {
            p.tell(Event::Failed {
                participant: conn.participant,
                connection: conn.kind,
                reason,
            });
        }
    }

    /// Notes that connection `index` has something to send, for `flush_dirty`.
    fn mark(&mut self, index: usize) {
        mark_in(&mut self.marked, &mut self.dirty, index);
    }

    fn flush_dirty(&mut self) {
        while let Some(index) = self.dirty.pop() {
            self.marked[index] = false;
            self.process(index);
        }
    }

    // --- Forwarding -------------------------------------------------------------------------

    fn forward(&mut self, index: usize, packet: RtpPacket) {
        let Some(conn) = self.conns[index].as_mut() else {
            return;
        };
        let participant = conn.participant;
        let ssrc = *packet.header.ssrc;
        let Some(mid) = conn.mid_of(ssrc) else {
            return;
        };
        let Some(SectionContent::Sending { source }) = conn.section(mid).map(|s| s.content.clone())
        else {
            return;
        };
        let codec = conn.codec(*packet.header.payload_type);
        let Some(p) = self.participants.get_mut(&participant) else {
            return;
        };
        let Some(sending) = p.sending.get_mut(&source) else {
            return;
        };
        if sending.ssrc.replace(ssrc) != Some(ssrc) {
            sending.reports.reset();
        }
        if let Some(info) = &packet.last_sender_info {
            sending
                .reports
                .report(info.ntp_time, info.rtp_time.numer() as u32);
        }
        let sent = sending.reports.sent_at(packet.header.timestamp);
        let became_live = !std::mem::replace(&mut sending.live, true);
        let paused = sending.paused;
        if !paused
            && source.kind() == MediaKind::Audio
            && let Some(level) = packet.header.ext_vals.audio_level
        {
            sending.levels.hear(level);
        }
        if became_live {
            p.tell(Event::Live {
                participant,
                source,
            });
        }
        if paused {
            return;
        }
        let key = (participant, source);
        let audio = source.kind() == MediaKind::Audio;
        // Before the stream's first report, when it arrived stands in.
        let wallclock = sent.map_or(packet.timestamp, |sent| {
            on_server_clock(&mut p.clock, sent, packet.timestamp)
        });
        let forwarded = Forwarded {
            key,
            ssrc,
            sequence: *packet.seq_no,
            timestamp: packet.header.timestamp,
            marker: packet.header.marker,
            payload_type: *packet.header.payload_type,
            codec,
            keyframe: codec.is_some_and(|c| is_keyframe(c, &packet.payload)),
            audio_level: packet.header.ext_vals.audio_level,
            voice_activity: packet.header.ext_vals.voice_activity,
            payload: packet.payload.clone(),
            wallclock,
        };
        // Borrowed beside what each route changes, never copied: this runs for every packet.
        let Self {
            routes,
            participants,
            conns,
            marked,
            dirty,
            ..
        } = self;
        let Some(routes) = routes.get(&key) else {
            return;
        };
        let now = Instant::now();
        let mut want_keyframe = false;
        for route in routes {
            let Some(receiver) = participants.get_mut(&route.receiver) else {
                continue;
            };
            let (deafened, on_hold) = (receiver.deafened, receiver.on_hold);
            let target = receiver.conn;
            let answered = conns[target].as_ref().map_or(0, |c| c.answered);
            let Some(out) = receiver.outs.get_mut(&route.mid) else {
                continue;
            };
            if !out.receiving || (deafened && audio) || on_hold {
                continue;
            }
            if out.revision > answered {
                // The receiver does not yet know whose this section is: audio waits for the
                // answer, and video starts on the keyframe asked for once it comes.
                if audio {
                    if out.held.len() == HELD_AUDIO_PACKETS {
                        out.held.pop_front();
                    }
                    out.held.push_back(forwarded.clone());
                }
                continue;
            }
            let Some(target_conn) = conns[target].as_mut() else {
                continue;
            };
            match send_on(out, target_conn, route.mid, &forwarded, now) {
                Sent::Written => mark_in(marked, dirty, target),
                Sent::WantsKeyframe => want_keyframe = true,
                Sent::Not => {}
            }
        }
        if want_keyframe {
            self.request_keyframe(key, KeyframeRequestKind::Pli);
        }
    }

    /// Sends on what `receiver`'s sections held while their offers were unanswered, for those
    /// whose offer now is.
    fn release_held(&mut self, receiver: ParticipantId) {
        let Some(p) = self.participants.get_mut(&receiver) else {
            return;
        };
        if p.on_hold {
            return;
        }
        let target = p.conn;
        let Some(conn) = self.conns[target].as_mut() else {
            return;
        };
        let now = Instant::now();
        let mut written = false;
        for (mid, out) in p.outs.iter_mut() {
            if out.held.is_empty() || out.revision > conn.answered {
                continue;
            }
            for forwarded in std::mem::take(&mut out.held) {
                written |= matches!(send_on(out, conn, *mid, &forwarded, now), Sent::Written);
            }
        }
        if written {
            self.mark(target);
        }
    }

    fn keyframe_requested(&mut self, index: usize, mid: Mid, kind: KeyframeRequestKind) {
        let Some(conn) = self.conns[index].as_ref() else {
            return;
        };
        let source = self
            .participants
            .get(&conn.participant)
            .and_then(|p| p.outs.get(&mid))
            .and_then(|out| out.source);
        if let Some(source) = source {
            self.request_keyframe(source, kind);
        }
    }

    /// Asks a video source for a keyframe, at most once per `KEYFRAME_REQUEST_INTERVAL`.
    fn request_keyframe(&mut self, (owner, source): SourceKey, kind: KeyframeRequestKind) {
        let now = Instant::now();
        let Some(p) = self.participants.get_mut(&owner) else {
            return;
        };
        let conn = if p.sending.get(&source).is_some_and(|s| s.external) {
            p.capture
        } else {
            Some(p.conn)
        };
        let Some(sending) = p.sending.get_mut(&source) else {
            return;
        };
        if sending
            .last_keyframe_request
            .is_some_and(|at| now.duration_since(at) < KEYFRAME_REQUEST_INTERVAL)
        {
            return;
        }
        let Some(ssrc) = sending.ssrc else {
            return;
        };
        sending.last_keyframe_request = Some(now);
        if let Some(index) = conn
            && let Some(conn) = self.conns[index].as_mut()
        {
            conn.request_keyframe(ssrc, kind);
            self.mark(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh audio section, as `Thread` makes one for an offer.
    fn section() -> Out {
        Out {
            content: SectionContent::AudioSlot { slot: 0 },
            kind: MediaKind::Audio,
            source: None,
            numbering: Numbering::default(),
            before_jump: None,
            sent: SentNumbers::default(),
            ts_offset: 0,
            last_ts: 0,
            last_at: None,
            receiving: true,
            revision: 0,
            held: VecDeque::new(),
            idle: false,
        }
    }

    /// One microphone's packet, as the thread reads it from str0m, numbered `sequence`.
    fn packet(sequence: u64, now: Instant) -> Forwarded {
        Forwarded {
            key: (ParticipantId(1), MediaSource::Microphone),
            ssrc: 7,
            sequence,
            timestamp: (sequence as u32).wrapping_mul(960),
            marker: false,
            payload_type: 111,
            codec: None,
            keyframe: false,
            audio_level: None,
            voice_activity: None,
            payload: Arc::from(&[][..]),
            wallclock: now,
        }
    }

    fn numbered(out: &mut Out, sequence: u64, now: Instant) -> Option<u64> {
        match out.number(&packet(sequence, now), now) {
            Numbered::At { sequence, .. } => Some(sequence),
            Numbered::Stale => None,
            Numbered::WantsKeyframe => panic!("an audio section never waits for a keyframe"),
        }
    }

    /// A fresh video section.
    fn video_section() -> Out {
        Out {
            content: SectionContent::Video {
                user: Uuid::nil(),
                source: MediaSource::Camera,
            },
            kind: MediaKind::Video,
            ..section()
        }
    }

    /// Participant `from`'s packet of `out`'s kind numbered `sequence`, and the section's number
    /// for it; `None` for one not sent, a video packet waiting for a keyframe among them.
    fn numbered_from(
        out: &mut Out,
        from: u64,
        sequence: u64,
        keyframe: bool,
        now: Instant,
    ) -> Option<u64> {
        let source = match out.kind {
            MediaKind::Audio => MediaSource::Microphone,
            MediaKind::Video => MediaSource::Camera,
        };
        let forwarded = Forwarded {
            key: (ParticipantId(from), source),
            keyframe,
            ..packet(sequence, now)
        };
        match out.number(&forwarded, now) {
            Numbered::At { sequence, .. } => Some(sequence),
            Numbered::Stale | Numbered::WantsKeyframe => None,
        }
    }

    /// Every number given out in `numbers`, failing on one given out twice.
    fn given_once(numbers: &[Option<u64>]) {
        let mut given = HashSet::new();
        for number in numbers.iter().flatten() {
            assert!(
                given.insert(*number),
                "{number} given out twice in {numbers:?}"
            );
        }
    }

    /// A new source's packets from before its first on the section, late behind it as a
    /// retransmission or a reordering, would take numbers the source before it had.
    #[test]
    fn a_switch_of_source_never_gives_out_a_number_again() {
        let now = Instant::now();
        for mut out in [section(), video_section()] {
            let mut numbers: Vec<_> = (1000..1100)
                .map(|sequence| numbered_from(&mut out, 1, sequence, true, now))
                .collect();
            assert_eq!(numbers.last(), Some(&Some(100)));
            let switched = [
                numbered_from(&mut out, 2, 5000, true, now),
                numbered_from(&mut out, 2, 4999, false, now),
                numbered_from(&mut out, 2, 4998, false, now),
                numbered_from(&mut out, 2, 5001, false, now),
            ];
            assert_eq!(switched, [Some(101), None, None, Some(102)]);
            numbers.extend(switched);
            given_once(&numbers);
        }
    }

    /// Past a jump, what is numbered below the packet it jumped to would take numbers from
    /// before the jump.
    #[test]
    fn a_jump_never_gives_out_a_number_again() {
        let now = Instant::now();
        let mut out = section();
        let mut numbers: Vec<_> = (1000..1010)
            .map(|sequence| numbered(&mut out, sequence, now))
            .collect();
        let jumped = 1009 + STREAM_STEP_MAX + 100;
        let after = [
            numbered(&mut out, jumped, now),
            numbered(&mut out, jumped - 1, now),
            numbered(&mut out, jumped - 2, now),
            numbered(&mut out, jumped + 1, now),
        ];
        assert_eq!(after, [None, None, None, Some(11)]);
        numbers.extend(after);
        given_once(&numbers);
    }

    /// Back from a jump that went on for a few packets, the stream's numbers would be the ones
    /// those packets took.
    #[test]
    fn a_return_from_a_jump_never_gives_out_a_number_again() {
        let now = Instant::now();
        let mut out = section();
        let mut numbers: Vec<_> = (1000..1010)
            .map(|sequence| numbered(&mut out, sequence, now))
            .collect();
        let jumped = 1009 + STREAM_STEP_MAX + 100;
        let gone_on: Vec<_> = (jumped..jumped + 4)
            .map(|sequence| numbered(&mut out, sequence, now))
            .collect();
        assert_eq!(gone_on, [None, Some(11), Some(12), Some(13)]);
        let back: Vec<_> = (1010..1014)
            .map(|sequence| numbered(&mut out, sequence, now))
            .collect();
        assert_eq!(back, [None, None, None, Some(14)]);
        numbers.extend(gone_on);
        numbers.extend(back);
        given_once(&numbers);
    }

    #[test]
    fn the_same_packet_twice_is_sent_once() {
        let now = Instant::now();
        let mut out = section();
        let numbers: Vec<_> = [1000, 1001, 1001, 1002]
            .iter()
            .map(|&sequence| numbered(&mut out, sequence, now))
            .collect();
        assert_eq!(numbers, [Some(1), Some(2), None, Some(3)]);
    }

    /// A packet lost on the way in and recovered later fills its gap, once.
    #[test]
    fn a_gap_filled_late_is_sent_once() {
        let now = Instant::now();
        let mut out = section();
        let numbers: Vec<_> = [1000, 1002, 1003, 1001, 1001]
            .iter()
            .map(|&sequence| numbered(&mut out, sequence, now))
            .collect();
        assert_eq!(numbers, [Some(1), Some(3), Some(4), Some(2), None]);
        // As far back as the window reaches, and no further.
        let mut out = section();
        assert_eq!(numbered(&mut out, 1000, now), Some(1));
        let newest = 1001 + SENT_WINDOW;
        assert_eq!(numbered(&mut out, newest, now), Some(SENT_WINDOW + 2));
        assert_eq!(numbered(&mut out, newest - (SENT_WINDOW - 1), now), Some(3));
        assert_eq!(numbered(&mut out, newest - SENT_WINDOW, now), None);
    }

    /// Sources switched between, late and repeated packets, and jumps of their numbering, in
    /// random order: no number is given out twice.
    #[test]
    fn no_number_is_given_out_twice() {
        let now = Instant::now();
        // xorshift64, seeded so a failure repeats.
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        };
        for round in 0..200 {
            let mut out = if round % 2 == 0 {
                section()
            } else {
                video_section()
            };
            // Each source's next sequence number, the stream it sends being 0..next.
            let mut next = [10_000_u64, 40_000, 70_000];
            let mut numbers = Vec::new();
            let mut from = 0;
            for _ in 0..400 {
                if random(10) == 0 {
                    from = random(3) as usize;
                }
                let sequence = match random(10) {
                    // A late, reordered, or repeated packet from up to 40 back.
                    0..=2 => next[from].saturating_sub(1 + random(40)),
                    // A jump its sender never made, either way.
                    3 => {
                        let far = STREAM_STEP_MAX + 1 + random(1000);
                        if random(2) == 0 {
                            next[from] + far
                        } else {
                            next[from].wrapping_sub(far)
                        }
                    }
                    _ => {
                        next[from] += 1 + random(3);
                        next[from] - 1
                    }
                };
                let keyframe = random(4) == 0;
                numbers.push(numbered_from(
                    &mut out,
                    from as u64,
                    sequence,
                    keyframe,
                    now,
                ));
            }
            given_once(&numbers);
        }
    }

    /// A packet numbered just before a stream's first, extended under the rollover counter
    /// RFC 3711's estimate gives it, lands near 2^64. Taken as the stream's newest, it would leave
    /// every later packet behind it and unsent; instead the section's numbering goes on unbroken
    /// whichever way the stream goes on.
    #[test]
    fn a_packet_extended_across_a_wrap_never_made_continues_the_numbering() {
        let now = Instant::now();
        let first: u64 = 1000;
        // str0m's extension of `first - 1` from `first`'s window once it has decrypted under a
        // rollover counter of 2^32 - 1: 2^16 below, modulo 2^64.
        let wrapped = (first - 1).wrapping_sub(1 << 16);
        let numbers = |sequences: &[u64]| {
            let mut out = section();
            sequences
                .iter()
                .map(|&sequence| numbered(&mut out, sequence, now))
                .collect::<Vec<_>>()
        };
        // Back where the stream stood: numbered as before the jump; a retransmission of what
        // was sent is not sent again.
        assert_eq!(
            numbers(&[
                first,
                first + 1,
                first + 2,
                wrapped,
                first + 3,
                first + 1,
                first + 4
            ]),
            [Some(1), Some(2), Some(3), None, Some(4), None, Some(5)]
        );
        // Going on from it: numbered on from the last.
        assert_eq!(
            numbers(&[
                first,
                first + 1,
                first + 2,
                wrapped,
                wrapped + 1,
                wrapped + 2
            ]),
            [Some(1), Some(2), Some(3), None, Some(4), Some(5)]
        );
    }

    /// Steps of up to 2^15 either way are a stream's own, and keep its numbering; one beyond, up
    /// or down, is a jump, and the packets going on from it are numbered on from the last.
    #[test]
    fn a_step_further_than_str0m_extends_one_continues_the_numbering() {
        let now = Instant::now();
        let first = 100_000;
        let step = STREAM_STEP_MAX;
        // `to`, and the packet after it, after the stream's first.
        let after = |to: u64| {
            let mut out = section();
            assert_eq!(numbered(&mut out, first, now), Some(1));
            [numbered(&mut out, to, now), numbered(&mut out, to + 1, now)]
        };
        assert_eq!(after(first + step - 1), [Some(step), Some(step + 1)]);
        assert_eq!(after(first + step), [Some(step + 1), Some(step + 2)]);
        assert_eq!(after(first + step + 1), [None, Some(2)]);
        assert_eq!(after(first - (step - 1)), [None, None]);
        assert_eq!(after(first - step), [None, None]);
        assert_eq!(after(first - (step + 1)), [None, Some(2)]);
    }

    /// What arrives from before a source began on a section is not sent, however near: it is
    /// numbered below the section's first, and what is below 0 would reach the receiver as a
    /// packet of a rollover counter 2^32 - 1, which taken as the newest would leave every later
    /// packet unsent.
    #[test]
    fn a_packet_from_before_a_source_began_is_not_sent() {
        let now = Instant::now();
        let mut out = section();
        assert_eq!(numbered(&mut out, 5000, now), Some(1));
        assert_eq!(numbered(&mut out, 4999, now), None);
        assert_eq!(numbered(&mut out, 4998, now), None);
        assert_eq!(numbered(&mut out, 3000, now), None);
        assert_eq!(numbered(&mut out, 5001, now), Some(2));
        assert_eq!(out.sent.highest, Some(2));
    }

    /// A packet sooner than the first places every later time of the sender's earlier, and none
    /// is placed after it arrived.
    #[test]
    fn a_senders_time_is_never_placed_after_it_arrived() {
        let ms = Duration::from_millis;
        let (sent, arrived) = (SystemTime::now(), Instant::now());
        let mut clock = None;
        // The first after 50 ms on the way, the next after 20: it stands at its arrival.
        assert_eq!(
            on_server_clock(&mut clock, sent, arrived + ms(50)),
            arrived + ms(50)
        );
        assert_eq!(
            on_server_clock(&mut clock, sent + ms(100), arrived + ms(120)),
            arrived + ms(120)
        );
        // A slower one, 80 ms on the way, keeps the 20 ms pairing: its capture, 20 ms after
        // the last's, falls 20 ms after the last's arrival, before its own.
        assert_eq!(
            on_server_clock(&mut clock, sent + ms(120), arrived + ms(200)),
            arrived + ms(140)
        );
        // From before the first: carried back from the pairing.
        assert_eq!(
            on_server_clock(&mut clock, sent, arrived + ms(500)),
            arrived + ms(20)
        );
    }

    fn key(proto: Protocol, port: u16) -> AddressKey {
        let local = SocketAddr::from(([10, 0, 0, 1], 3478));
        (proto, local, SocketAddr::from(([10, 0, 0, 2], port)))
    }

    /// UDP keys on ports 1 to `count`, in that order.
    fn udp_keys(count: u16) -> Vec<AddressKey> {
        (1..=count).map(|port| key(Protocol::Udp, port)).collect()
    }

    /// When each key was used: its port in milliseconds after `since`.
    fn by_port(since: Instant) -> impl Fn(&AddressKey) -> Option<Instant> {
        move |key| Some(since + Duration::from_millis(u64::from(key.2.port())))
    }

    #[test]
    fn a_tcp_key_is_never_forgotten() {
        let now = Instant::now();
        let share = u16::try_from(MAX_ADDRESSES_PER_CONNECTION).unwrap();
        // The TCP key, on port 0, is the idlest.
        let mut paired = vec![key(Protocol::Tcp, 0)];
        paired.extend(udp_keys(share + 1));
        assert_eq!(address_to_forget(&paired, by_port(now)), Some(1));
    }

    #[test]
    fn a_connections_share_of_udp_keys_is_kept_whole() {
        let now = Instant::now();
        let share = u16::try_from(MAX_ADDRESSES_PER_CONNECTION).unwrap();
        let mut paired = vec![key(Protocol::Tcp, 0)];
        paired.extend(udp_keys(share));
        assert_eq!(address_to_forget(&paired, by_port(now)), None);
    }

    #[test]
    fn the_key_just_added_stays_when_every_key_was_used_at_once() {
        let now = Instant::now();
        let share = u16::try_from(MAX_ADDRESSES_PER_CONNECTION).unwrap();
        let paired = udp_keys(share + 1);
        assert_eq!(address_to_forget(&paired, |_| Some(now)), Some(0));
    }

    #[test]
    fn a_listener_whose_accept_is_backing_off_is_left_out_of_the_wait_until_it_resumes() {
        let loopback = std::net::IpAddr::from([127, 0, 0, 1]);
        let mut listeners = [
            Listener::bind(loopback, None, 0).expect("a listener"),
            Listener::bind(loopback, None, 0).expect("a listener"),
        ];
        let now = Instant::now();
        let mut fds = Vec::new();
        assert_eq!(watch_listeners(&listeners, now, &mut fds), None);
        let watched: Vec<_> = fds.iter().map(|fd| fd.fd).collect();
        assert!(watched.iter().all(|fd| *fd >= 0), "{watched:?}");

        let wait = listeners[1].accept_backoff.failed(now);
        fds.clear();
        assert_eq!(watch_listeners(&listeners, now, &mut fds), Some(now + wait));
        assert_eq!(
            fds.iter().map(|fd| fd.fd).collect::<Vec<_>>(),
            [watched[0], watched[1], watched[2], -1],
            "the second's TCP socket is passed over"
        );

        fds.clear();
        assert_eq!(watch_listeners(&listeners, now + wait, &mut fds), None);
        assert_eq!(fds.iter().map(|fd| fd.fd).collect::<Vec<_>>(), watched);
    }
}
