//! A file played: read, demuxed, and decoded on a thread of its own, its sound handed to a
//! speaker and its pictures to whoever draws them, each picture when the sound beside it is
//! heard.
//!
//! The clock is what has been heard ([`Ring::heard`]) while the file has sound and a speaker
//! takes it; a file with no sound, or played with no speaker, keeps time by the system's clock.
//! Pictures are taken by the drawer ([`Player::picture`]) when the clock reaches them, so a
//! picture is never shown before its sound is heard, nor long after.

use crate::audio::{AudioDecoder, Decoded};
use crate::frame::{Painter, Picture, fitted};
use crate::output::{RATE, Ring, Speaker};
use crate::probe::{Info, ProbeFailure};
use crate::source::{Failure, Fetch, RemoteFile};
use crate::video::{Image, VideoDecoder, VideoDecoders, is_key};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::video::{VideoCodecId, VideoCodecParameters};
use symphonia::core::formats::{FormatReader, SeekMode, SeekTo};
use symphonia::core::packet::Packet;
use symphonia::core::units::{Time, TimeBase};

/// Opens a speaker to play a ring through, where the build has one.
pub type OpenSpeaker = Arc<dyn Fn(Arc<Ring>) -> Option<Box<dyn Speaker>> + Send + Sync>;

/// How many pictures are made ahead of the clock.
const PICTURES_AHEAD: usize = 8;

/// How many bytes of packets read for one track may wait while the other's are wanted: a file
/// whose tracks are far apart is read this far ahead before it stalls.
const MAX_QUEUED_BYTES: usize = 64 << 20;

/// How long the speaker may take nothing while sound waits before the player stops waiting on
/// it and keeps time by the system's clock, without sound.
const SPEAKER_STALL: Duration = Duration::from_millis(1500);

/// How often the player's thread looks again while it plays and has nothing to do.
const TICK: Duration = Duration::from_millis(5);

/// A picture this late when decoded is not made at all, unless none has been made for
/// [`LONGEST_UNPAINTED`]: a decoder falling behind skips pictures rather than lag.
const LATE: f64 = 0.05;
const LONGEST_UNPAINTED: f64 = 0.25;

/// What a player is given.
pub struct Options {
    pub fetch: Arc<dyn Fetch>,
    pub url: String,
    /// The attachment's media type, which tells the demuxer what to expect.
    pub content_type: Option<String>,
    /// The speaker its sound plays through; with none, a file is played without sound.
    pub speaker: Option<OpenSpeaker>,
    pub decoders: Arc<dyn VideoDecoders>,
    /// Told on the player's thread whenever its state changes or a picture is made, so the
    /// drawer looks again.
    pub notify: Arc<dyn Fn() + Send + Sync>,
    /// The room pictures are drawn in, in pixels.
    pub room: (u32, u32),
    /// The level sound plays at, from 0 to 1.
    pub gain: f32,
}

/// Where a player is.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// Reading what the file holds.
    Opening,
    /// Opened, and not playing.
    Paused,
    Playing,
    /// Played to its end.
    Ended,
    Failed(PlayFailure),
}

/// Why a file was not played.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayFailure {
    /// The file could not be read.
    Read(Failure),
    /// The file was read, and this build cannot play it.
    Unplayable(String),
    /// The file's picture is in `codec`, which none of the decoders this build was handed opens,
    /// so the file is not played, as a browser that cannot decode a video's picture does not
    /// play it.
    NoDecoder { codec: VideoCodecId, why: String },
}

impl std::fmt::Display for PlayFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlayFailure::Read(failure) => failure.fmt(f),
            PlayFailure::Unplayable(why) => f.write_str(why),
            PlayFailure::NoDecoder { why, .. } => f.write_str(why),
        }
    }
}

/// A player's state, as the drawer reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub status: Status,
    /// Where it is, in seconds.
    pub position: f64,
    /// How long the file plays, where known: from its container, or once it has ended.
    pub duration: Option<f64>,
    /// The size of its picture, for a file with one.
    pub video: Option<(u32, u32)>,
    /// Whether it plays sound.
    pub audible: bool,
}

/// What keeps a player's time.
enum Source {
    /// What a speaker has played of the player's ring.
    Heard(Arc<Ring>),
    /// The system's clock, since the moment it last started.
    Wall(Option<Instant>),
}

struct Clock {
    /// The position the source's time is counted from.
    base: f64,
    source: Source,
    /// Where the clock stands while it does not run.
    held: Option<f64>,
}

impl Clock {
    fn position(&self, now: Instant) -> f64 {
        if let Some(held) = self.held {
            return held;
        }
        match &self.source {
            Source::Heard(ring) => self.base + ring.heard(now) / f64::from(RATE),
            Source::Wall(Some(since)) => {
                self.base + now.saturating_duration_since(*since).as_secs_f64()
            }
            Source::Wall(None) => self.base,
        }
    }

    fn hold(&mut self, now: Instant) {
        if self.held.is_none() {
            self.held = Some(self.position(now));
        }
    }

    /// Runs the clock from where it is held.
    fn run(&mut self, now: Instant) {
        let Some(held) = self.held.take() else {
            return;
        };
        if let Source::Wall(since) = &mut self.source {
            self.base = held;
            *since = Some(now);
        }
    }

    /// Starts the clock again at `at`, held or not as it was.
    fn restart(&mut self, at: f64, now: Instant) {
        self.base = at;
        if let Source::Wall(since) = &mut self.source {
            *since = Some(now);
        }
        if self.held.is_some() {
            self.held = Some(at);
        }
    }

    /// Keeps time by the system's clock from here on, from where it stands.
    fn switch_to_wall(&mut self, now: Instant) {
        let at = self.position(now);
        self.base = at;
        self.source = Source::Wall(Some(now));
        if self.held.is_some() {
            self.held = Some(at);
        }
    }
}

struct Shared {
    status: Status,
    duration: Option<f64>,
    video: Option<(u32, u32)>,
    audible: bool,
    clock: Clock,
    /// Pictures made and waiting for the clock, in the order they are shown.
    pictures: VecDeque<Picture>,
    shown: Option<Arc<Picture>>,
}

enum Command {
    Play,
    Pause,
    Seek(f64),
    Gain(f32),
    Room(u32, u32),
}

/// A file being played. Dropping it stops its thread.
pub struct Player {
    shared: Arc<Mutex<Shared>>,
    commands: Sender<Command>,
    stop: Arc<AtomicBool>,
}

impl Player {
    /// Opens `options.url` on a thread of its own, paused at its start.
    pub fn open(options: Options) -> Player {
        let shared = Arc::new(Mutex::new(Shared {
            status: Status::Opening,
            duration: None,
            video: None,
            audible: false,
            clock: Clock {
                base: 0.0,
                source: Source::Wall(None),
                held: Some(0.0),
            },
            pictures: VecDeque::new(),
            shown: None,
        }));
        let (commands, received) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_shared = shared.clone();
        let thread_stop = stop.clone();
        let spawned = std::thread::Builder::new()
            .name("aspen-media".into())
            .spawn(move || run(options, thread_shared, received, thread_stop));
        if let Err(error) = spawned {
            log::warn!("no thread for the player: {error}");
            lock(&shared).status =
                Status::Failed(PlayFailure::Unplayable("no thread for the player".into()));
        }
        Player {
            shared,
            commands,
            stop,
        }
    }

    pub fn play(&self) {
        let _ = self.commands.send(Command::Play);
    }

    pub fn pause(&self) {
        let _ = self.commands.send(Command::Pause);
    }

    /// Moves to `seconds` in, playing on from there if it was playing.
    pub fn seek(&self, seconds: f64) {
        let _ = self.commands.send(Command::Seek(seconds));
    }

    /// The level sound plays at, from 0 to 1.
    pub fn set_gain(&self, gain: f32) {
        let _ = self.commands.send(Command::Gain(gain));
    }

    /// The room pictures are drawn in, in pixels, which pictures made from now on fit.
    pub fn set_room(&self, width: u32, height: u32) {
        let _ = self.commands.send(Command::Room(width, height));
    }

    pub fn state(&self) -> State {
        let shared = lock(&self.shared);
        let position = shared.clock.position(Instant::now());
        State {
            status: shared.status.clone(),
            position: shared
                .duration
                .map_or(position, |duration| position.min(duration)),
            duration: shared.duration,
            video: shared.video,
            audible: shared.audible,
        }
    }

    /// The picture to show at `now`: the last whose time the clock has reached, those before it
    /// let go.
    pub fn picture(&self, now: Instant) -> Option<Arc<Picture>> {
        let mut shared = lock(&self.shared);
        let position = shared.clock.position(now);
        while shared
            .pictures
            .front()
            .is_some_and(|picture| picture.at <= position)
        {
            if let Some(picture) = shared.pictures.pop_front() {
                shared.shown = Some(Arc::new(picture));
            }
        }
        shared.shown.clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The sound being played.
struct AudioTrack {
    id: u32,
    decoder: AudioDecoder,
    packets: Packets,
    /// What was decoded and has not yet fit in the ring; once all of it has, its `start` is the
    /// time the ring's next frame stands for.
    pending: Decoded,
    /// What was decoded to start later than the ring's next frame, waiting for the silence
    /// before it to be written, so each sound is heard at its time.
    after_gap: Option<Decoded>,
    ring: Arc<Ring>,
    speaker: Box<dyn Speaker>,
    /// The decoder's last sound has been decoded.
    finished: bool,
    /// When the speaker was last seen taking sound, or asked to.
    seen_taking: Instant,
}

/// The picture being shown.
struct VideoTrack {
    id: u32,
    params: VideoCodecParameters,
    time_base: TimeBase,
    decoder: Box<dyn VideoDecoder>,
    packets: Packets,
    painter: Painter,
    /// Packets are skipped until a key frame, as after a seek or a packet that did not decode.
    waiting_for_key: bool,
    finished: bool,
    /// When a picture was last made, in the file's time.
    last_painted: Option<f64>,
    /// The last picture decoded before where the last seek went, not yet shown: it is shown
    /// there when the next is after it, as the picture showing at that moment.
    before: Option<Image>,
}

#[derive(Default)]
struct Packets {
    queue: VecDeque<Packet>,
    bytes: usize,
}

impl Packets {
    fn push(&mut self, packet: Packet) {
        self.bytes += packet.data.len();
        self.queue.push_back(packet);
    }

    fn pop(&mut self) -> Option<Packet> {
        let packet = self.queue.pop_front()?;
        self.bytes -= packet.data.len();
        Some(packet)
    }

    fn clear(&mut self) {
        self.queue.clear();
        self.bytes = 0;
    }
}

struct Worker {
    options: Options,
    shared: Arc<Mutex<Shared>>,
    format: Box<dyn FormatReader>,
    audio: Option<AudioTrack>,
    video: Option<VideoTrack>,
    /// The demuxer has given its last packet.
    end_of_file: bool,
    /// Sound and pictures before this are not played: where the last seek went.
    from: f64,
    playing: bool,
    /// A picture is wanted while paused: the one at `from`, after a seek.
    still_wanted: bool,
    room: (u32, u32),
    gain: f32,
}

fn run(
    options: Options,
    shared: Arc<Mutex<Shared>>,
    commands: Receiver<Command>,
    stop: Arc<AtomicBool>,
) {
    let notify = options.notify.clone();
    let mut worker = match Worker::open(options, shared.clone(), stop.clone()) {
        Ok(worker) => worker,
        Err(failure) => {
            lock(&shared).status = Status::Failed(failure);
            notify();
            return;
        }
    };
    notify();
    while !stop.load(Ordering::Acquire) {
        let busy = worker.playing || worker.still_wanted;
        let command = if busy {
            match commands.recv_timeout(Duration::ZERO) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            // Waking now and then to see whether the player was dropped.
            match commands.recv_timeout(Duration::from_millis(250)) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        if let Some(command) = command {
            worker.command(command);
            notify();
            continue;
        }
        let progressed = worker.work();
        if worker.check_end() {
            notify();
        }
        if !progressed {
            std::thread::sleep(TICK);
        }
    }
    worker.stop();
}

impl Worker {
    fn open(
        options: Options,
        shared: Arc<Mutex<Shared>>,
        stop: Arc<AtomicBool>,
    ) -> Result<Worker, PlayFailure> {
        let file = RemoteFile::open(options.fetch.clone(), &options.url, stop)
            .map_err(PlayFailure::Read)?;
        let opened =
            crate::probe::open(file, options.content_type.as_deref()).map_err(|failure| {
                match failure {
                    ProbeFailure::Read(failure) => PlayFailure::Read(failure),
                    ProbeFailure::Unreadable(why) => PlayFailure::Unplayable(why),
                }
            })?;
        let Info {
            duration,
            audio,
            video,
        } = opened.info;
        let format = opened.format;
        let video = match video {
            Some(video) => {
                let track = format.tracks().iter().find(|track| track.id == video.id);
                let params = match track.and_then(|track| track.codec_params.as_ref()) {
                    Some(CodecParameters::Video(params)) => Some(params.clone()),
                    _ => None,
                };
                let time_base = track.and_then(|track| track.time_base);
                match (params, time_base) {
                    (Some(params), Some(time_base)) => match options.decoders.open(&params) {
                        Ok(decoder) => Some(VideoTrack {
                            id: video.id,
                            params,
                            time_base,
                            decoder,
                            packets: Packets::default(),
                            painter: Painter::default(),
                            waiting_for_key: true,
                            finished: false,
                            last_painted: None,
                            before: None,
                        }),
                        Err(why) => {
                            return Err(PlayFailure::NoDecoder {
                                codec: params.codec,
                                why,
                            });
                        }
                    },
                    _ => {
                        return Err(PlayFailure::Unplayable(
                            "the picture's codec is not given".into(),
                        ));
                    }
                }
            }
            None => None,
        };
        let audio = match audio {
            Some(id) => {
                let track = format.tracks().iter().find(|track| track.id == id).cloned();
                let decoder = track.as_ref().map(AudioDecoder::new);
                match (decoder, &options.speaker) {
                    (Some(Ok(decoder)), Some(open_speaker)) => {
                        let ring = Arc::new(Ring::new());
                        ring.set_gain(options.gain);
                        match open_speaker(ring.clone()) {
                            Some(speaker) => Some(AudioTrack {
                                id,
                                decoder,
                                packets: Packets::default(),
                                pending: Decoded::default(),
                                after_gap: None,
                                ring,
                                speaker,
                                finished: false,
                                seen_taking: Instant::now(),
                            }),
                            None if video.is_some() => None,
                            None => {
                                return Err(PlayFailure::Unplayable(
                                    "no speaker to play the sound".into(),
                                ));
                            }
                        }
                    }
                    // A video whose sound cannot be played is shown without it.
                    (Some(Err(why)), _) if video.is_none() => {
                        return Err(PlayFailure::Unplayable(why.to_string()));
                    }
                    (_, None) if video.is_none() => {
                        return Err(PlayFailure::Unplayable("this build plays no sound".into()));
                    }
                    (Some(Err(why)), _) => {
                        log::info!("a video plays without its sound: {why}");
                        None
                    }
                    _ => None,
                }
            }
            None => None,
        };
        if audio.is_none() && video.is_none() {
            return Err(PlayFailure::Unplayable(
                "the file holds nothing to play".into(),
            ));
        }
        {
            let mut shared = lock(&shared);
            shared.status = Status::Paused;
            shared.duration = duration;
            shared.video = video.as_ref().map(|video| {
                (
                    video.params.width.map_or(0, u32::from),
                    video.params.height.map_or(0, u32::from),
                )
            });
            shared.audible = audio.is_some();
            shared.clock.source = match &audio {
                Some(audio) => Source::Heard(audio.ring.clone()),
                None => Source::Wall(None),
            };
        }
        Ok(Worker {
            room: options.room,
            gain: options.gain,
            options,
            shared,
            format,
            audio,
            video,
            end_of_file: false,
            from: 0.0,
            playing: false,
            still_wanted: false,
        })
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        lock(&self.shared)
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Play => {
                let ended = matches!(self.shared().status, Status::Ended);
                if ended {
                    // Played again from its start, as a browser's element does.
                    self.seek(0.0);
                }
                self.playing = true;
                self.still_wanted = false;
                if let Some(audio) = &mut self.audio {
                    audio.ring.set_playing(true);
                    audio.speaker.set_active(true);
                    audio.seen_taking = Instant::now();
                }
                let mut shared = self.shared();
                shared.status = Status::Playing;
                shared.clock.run(Instant::now());
            }
            Command::Pause => {
                self.pause();
            }
            Command::Seek(seconds) => self.seek(seconds),
            Command::Gain(gain) => {
                self.gain = gain;
                if let Some(audio) = &self.audio {
                    audio.ring.set_gain(gain);
                }
            }
            Command::Room(width, height) => self.room = (width, height),
        }
    }

    fn pause(&mut self) {
        self.playing = false;
        if let Some(audio) = &self.audio {
            audio.ring.set_playing(false);
            audio.speaker.set_active(false);
        }
        let mut shared = self.shared();
        shared.clock.hold(Instant::now());
        if matches!(shared.status, Status::Playing) {
            shared.status = Status::Paused;
        }
    }

    fn seek(&mut self, seconds: f64) {
        let duration = self.shared().duration;
        let target = duration
            .map_or(seconds, |duration| seconds.min(duration))
            .max(0.0);
        if let Some(audio) = &mut self.audio {
            audio.ring.flush();
            audio.packets.clear();
            audio.pending = Decoded {
                start: target,
                samples: Vec::new(),
            };
            audio.after_gap = None;
            audio.decoder.reset();
            audio.finished = false;
        }
        if let Some(video) = &mut self.video {
            video.packets.clear();
            video.decoder.reset();
            video.waiting_for_key = true;
            video.finished = false;
            video.last_painted = None;
            video.before = None;
        }
        self.end_of_file = false;
        self.from = target;
        self.reposition(target);
        {
            let mut shared = self.shared();
            shared.pictures.clear();
            shared.clock.restart(target, Instant::now());
            if matches!(shared.status, Status::Ended) {
                shared.status = Status::Paused;
            }
        }
        self.still_wanted = !self.playing && self.video.is_some();
    }

    /// Moves the demuxer to `target`, and for a video, back until its first packet of picture is
    /// a key frame at or before it: Matroska's seeks land on the block at the time, which is
    /// seldom one.
    fn reposition(&mut self, target: f64) {
        let track_id = self
            .video
            .as_ref()
            .map(|video| video.id)
            .or(self.audio.as_ref().map(|audio| audio.id));
        let mut back = 0.0;
        loop {
            let from = (target - back).max(0.0);
            let sought = Time::try_from_secs_f64(from).and_then(|time| {
                self.format
                    .seek(SeekMode::Accurate, SeekTo::Time { time, track_id })
                    .ok()
            });
            if sought.is_none() {
                log::info!("the file could not be sought to {from:.3} s");
                if from > 0.0 {
                    back = target;
                    continue;
                }
                return;
            }
            let Some(video) = &self.video else {
                return;
            };
            // Read until the first key frame, keeping what is read.
            let mut read = Vec::new();
            let mut bytes = 0;
            let key_at = loop {
                match self.format.next_packet() {
                    Ok(Some(packet)) => {
                        bytes += packet.data.len();
                        let key =
                            packet.track_id == video.id && is_key(&video.params, &packet.data);
                        let at = seconds(video.time_base, packet.pts.get());
                        read.push(packet);
                        if key {
                            break Some(at);
                        }
                        if bytes > MAX_QUEUED_BYTES {
                            break None;
                        }
                    }
                    _ => break None,
                }
            };
            let found = key_at.is_some_and(|at| at <= target + 0.001);
            if found || from <= 0.0 {
                for packet in read {
                    self.route(packet);
                }
                return;
            }
            back = if back == 0.0 { 1.0 } else { back * 2.0 };
        }
    }

    /// Queues `packet` for the track it belongs to.
    fn route(&mut self, packet: Packet) {
        if let Some(audio) = &mut self.audio
            && packet.track_id == audio.id
        {
            audio.packets.push(packet);
        } else if let Some(video) = &mut self.video
            && packet.track_id == video.id
        {
            video.packets.push(packet);
        }
    }

    /// Does what can be done now; false when nothing could be.
    fn work(&mut self) -> bool {
        let mut progressed = false;
        if self.playing {
            progressed |= self.feed_audio();
        }
        progressed |= self.feed_video();
        if self.wants_packets() {
            progressed |= self.read_packet();
        }
        if self.playing {
            self.watch_speaker();
        }
        progressed
    }

    /// Whether a track wants a packet it has none of.
    fn wants_packets(&self) -> bool {
        if self.end_of_file {
            return false;
        }
        let audio_wants = self.playing
            && self.audio.as_ref().is_some_and(|audio| {
                audio.packets.queue.is_empty()
                    && audio.pending.samples.is_empty()
                    && audio.after_gap.is_none()
            });
        let video_wants = self
            .video
            .as_ref()
            .is_some_and(|video| video.packets.queue.is_empty() && self.pictures_wanted());
        let over = |packets: Option<&Packets>| packets.is_some_and(|p| p.bytes > MAX_QUEUED_BYTES);
        (audio_wants || video_wants)
            && !over(self.audio.as_ref().map(|audio| &audio.packets))
            && !over(self.video.as_ref().map(|video| &video.packets))
    }

    fn pictures_wanted(&self) -> bool {
        (self.playing || self.still_wanted) && self.shared().pictures.len() < PICTURES_AHEAD
    }

    fn read_packet(&mut self) -> bool {
        match self.format.next_packet() {
            Ok(Some(packet)) => {
                self.route(packet);
                true
            }
            Ok(None) => {
                self.end_of_file = true;
                true
            }
            Err(error) => {
                log::info!("the file's packets end early: {error}");
                self.end_of_file = true;
                true
            }
        }
    }

    fn feed_audio(&mut self) -> bool {
        let Some(audio) = &mut self.audio else {
            return false;
        };
        let mut progressed = false;
        loop {
            if !audio.pending.samples.is_empty() {
                let frames = audio.ring.write(&audio.pending.samples);
                if frames == 0 {
                    return progressed;
                }
                audio
                    .pending
                    .samples
                    .drain(..frames * crate::output::CHANNELS);
                audio.pending.start += frames as f64 / f64::from(RATE);
                progressed = true;
                continue;
            }
            if let Some(later) = audio.after_gap.take() {
                let gap = ((later.start - audio.pending.start) * f64::from(RATE)).round();
                if gap >= 1.0 {
                    // Written a second at a time, so a long gap is never held whole.
                    let frames = (gap as usize).min(RATE as usize);
                    audio.pending.samples = vec![0.0; frames * crate::output::CHANNELS];
                    audio.after_gap = Some(later);
                } else {
                    audio.pending = later;
                }
                continue;
            }
            let mut decoded = match audio.packets.pop() {
                Some(packet) => audio.decoder.decode(&packet),
                None if self.end_of_file && !audio.finished => {
                    audio.finished = true;
                    audio.decoder.finish()
                }
                None => return progressed,
            };
            progressed = true;
            // What overlaps what was written already, or comes before a seek's target, is not
            // played.
            decoded.drop_before(audio.pending.start.max(self.from));
            if !decoded.samples.is_empty() {
                audio.after_gap = Some(decoded);
            }
        }
    }

    fn feed_video(&mut self) -> bool {
        if !self.pictures_wanted() {
            return false;
        }
        let position = self.shared().clock.position(Instant::now());
        let Some(video) = &mut self.video else {
            return false;
        };
        let images = match video.packets.pop() {
            Some(packet) => {
                if video.waiting_for_key {
                    if !is_key(&video.params, &packet.data) {
                        return true;
                    }
                    video.waiting_for_key = false;
                }
                match video.decoder.decode(&packet.data, packet.pts.get()) {
                    Ok(images) => images,
                    Err(why) => {
                        log::info!("a picture did not decode: {why}");
                        video.waiting_for_key = true;
                        return true;
                    }
                }
            }
            None if self.end_of_file && !video.finished => {
                video.finished = true;
                video.decoder.flush()
            }
            None => return false,
        };
        let flushed = video.finished;
        let mut ready = Vec::new();
        for image in images {
            let at = seconds(video.time_base, image.pts);
            if at < self.from - 0.001 {
                // Decoded on the way from the key frame to where the seek went.
                video.before = Some(image);
                continue;
            }
            if let Some(before) = video.before.take()
                && at > self.from + 0.001
            {
                ready.push((before, self.from));
            }
            ready.push((image, at));
        }
        if flushed && let Some(before) = video.before.take() {
            ready.push((before, self.from));
        }
        let mut shown = false;
        for (image, at) in ready {
            if self.still_wanted {
                // The still of a paused seek: the picture showing where it went.
                if let Some(picture) = paint(video, &image, at, self.room) {
                    lock(&self.shared).shown = Some(Arc::new(picture));
                    shown = true;
                }
                self.still_wanted = false;
                continue;
            }
            let late = self.playing
                && at < position - LATE
                && video
                    .last_painted
                    .is_some_and(|last| at - last < LONGEST_UNPAINTED);
            if late {
                continue;
            }
            if let Some(picture) = paint(video, &image, at, self.room) {
                let mut shared = lock(&self.shared);
                let index = shared
                    .pictures
                    .partition_point(|queued| queued.at <= picture.at);
                shared.pictures.insert(index, picture);
                shown = true;
            }
        }
        if shown {
            (self.options.notify)();
        }
        true
    }

    /// Stops waiting on a speaker that takes nothing, keeping time by the system's clock.
    fn watch_speaker(&mut self) {
        let Some(audio) = &mut self.audio else {
            return;
        };
        let now = Instant::now();
        if let Some(pulled) = audio.ring.last_pull() {
            audio.seen_taking = audio.seen_taking.max(pulled);
        }
        if audio.ring.queued() == 0
            || now.saturating_duration_since(audio.seen_taking) < SPEAKER_STALL
        {
            return;
        }
        log::warn!("the speaker takes no sound; playing on without it");
        audio.ring.set_playing(false);
        audio.speaker.set_active(false);
        self.audio = None;
        let mut shared = self.shared();
        shared.clock.switch_to_wall(now);
        shared.audible = false;
    }

    /// Ends the playing once everything has been heard and shown; true when it did.
    fn check_end(&mut self) -> bool {
        if !self.playing || !self.end_of_file {
            return false;
        }
        let now = Instant::now();
        let audio_done = self.audio.as_ref().is_none_or(|audio| {
            audio.finished
                && audio.packets.queue.is_empty()
                && audio.pending.samples.is_empty()
                && audio.after_gap.is_none()
                && audio.ring.drained(now)
        });
        let video_done = self
            .video
            .as_ref()
            .is_none_or(|video| video.finished && video.packets.queue.is_empty())
            && self.shared().pictures.is_empty();
        if audio_done && !video_done && self.audio.is_some() {
            // The sound ended before the picture: the picture keeps time on its own.
            let mut shared = self.shared();
            if matches!(shared.clock.source, Source::Heard(_)) {
                shared.clock.switch_to_wall(now);
            }
            return false;
        }
        if !(audio_done && video_done) {
            return false;
        }
        self.playing = false;
        if let Some(audio) = &self.audio {
            audio.ring.set_playing(false);
            audio.speaker.set_active(false);
        }
        let mut shared = self.shared();
        shared.clock.hold(now);
        let end = shared.clock.position(now);
        // Its length is where it ended, as a browser's element says once it has ended.
        let duration = shared.duration.map_or(end, |duration| duration.max(end));
        shared.duration = Some(duration);
        shared.clock.held = Some(duration);
        shared.status = Status::Ended;
        true
    }

    fn stop(&mut self) {
        if let Some(audio) = &self.audio {
            audio.ring.set_playing(false);
            audio.speaker.set_active(false);
        }
    }
}

/// `image` made a picture shown `at`, fitting `room`.
fn paint(video: &mut VideoTrack, image: &Image, at: f64, room: (u32, u32)) -> Option<Picture> {
    let size = fitted(image.width, image.height, room);
    match video.painter.paint(image, at, size) {
        Ok(picture) => {
            video.last_painted = Some(at);
            Some(picture)
        }
        Err(why) => {
            log::info!("a picture could not be made: {why}");
            None
        }
    }
}

fn seconds(time_base: TimeBase, ticks: i64) -> f64 {
    ticks as f64 * f64::from(time_base.numer.get()) / f64::from(time_base.denom.get())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use crate::video::NoVideo;

    #[test]
    fn a_sound_plays_to_its_end_and_says_its_length() {
        let heard = Arc::default();
        let player = fixture_player(
            "unknown-length.webm",
            Some(speaker(Duration::from_millis(20), heard)),
            Arc::new(NoVideo),
        );
        let state = opened(&player);
        assert_eq!(state.status, Status::Paused);
        assert_eq!(state.duration, None);
        let started = Instant::now();
        player.play();
        let state = wait_for(&player, Duration::from_secs(6), |status| {
            matches!(status, Status::Ended)
        });
        assert_eq!(state.status, Status::Ended);
        let duration = state.duration.unwrap();
        assert!((duration - 2.0).abs() < 0.05, "{duration}");
        assert_eq!(state.position, duration);
        let took = started.elapsed().as_secs_f64();
        assert!((1.95..2.5).contains(&took), "{took}");
    }

    #[test]
    fn a_pause_holds_the_position_and_play_goes_on_from_it() {
        let heard = Arc::default();
        let player = fixture_player(
            "tone.opus",
            Some(speaker(Duration::from_millis(20), heard)),
            Arc::new(NoVideo),
        );
        opened(&player);
        player.play();
        std::thread::sleep(Duration::from_millis(500));
        player.pause();
        let paused = wait_for(&player, Duration::from_secs(1), |status| {
            matches!(status, Status::Paused)
        });
        assert!((0.3..0.7).contains(&paused.position), "{}", paused.position);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(player.state().position, paused.position);
        player.play();
        std::thread::sleep(Duration::from_millis(300));
        let position = player.state().position;
        assert!(position > paused.position + 0.1, "{position}");
    }

    #[test]
    fn a_seek_plays_on_from_where_it_went() {
        let heard = Arc::default();
        let player = fixture_player(
            "tone.m4a",
            Some(speaker(Duration::from_millis(20), heard)),
            Arc::new(NoVideo),
        );
        opened(&player);
        player.seek(1.5);
        player.play();
        let started = Instant::now();
        let state = wait_for(&player, Duration::from_secs(3), |status| {
            matches!(status, Status::Ended)
        });
        assert_eq!(state.status, Status::Ended);
        let took = started.elapsed().as_secs_f64();
        assert!((0.45..0.8).contains(&took), "{took}");
        // Played again from its start once ended.
        player.play();
        std::thread::sleep(Duration::from_millis(200));
        let position = player.state().position;
        assert!(position < 0.5, "{position}");
    }

    #[test]
    fn a_sound_with_no_speaker_cannot_be_played() {
        let player = fixture_player("tone.mp3", None, Arc::new(NoVideo));
        assert!(matches!(
            opened(&player).status,
            Status::Failed(PlayFailure::Unplayable(_))
        ));
    }

    #[test]
    fn a_video_no_decoder_reads_cannot_be_played() {
        let heard = Arc::default();
        let player = fixture_player(
            "sync-vp9.webm",
            Some(speaker(Duration::from_millis(20), heard)),
            Arc::new(NoVideo),
        );
        assert!(matches!(
            opened(&player).status,
            Status::Failed(PlayFailure::NoDecoder { codec, .. })
                if codec == crate::video::codecs::CODEC_ID_VP9
        ));
    }

    #[test]
    fn what_is_no_media_fails_to_play() {
        let player = Player::open(Options {
            fetch: Memory::new(vec![1; 4000]),
            url: "x".into(),
            content_type: None,
            speaker: None,
            decoders: Arc::new(NoVideo),
            notify: Arc::new(|| {}),
            room: (64, 48),
            gain: 1.0,
        });
        assert!(matches!(opened(&player).status, Status::Failed(_)));
    }

    #[test]
    fn each_picture_is_shown_when_the_sound_beside_it_is_heard() {
        // A speaker holding 60 ms, as a Bluetooth headset might: the picture waits for it. The
        // grey decoders' pictures are known by their time.
        let offsets = sync_offsets(
            "sync-vp9.webm",
            Arc::new(GreyDecoders),
            Duration::from_millis(60),
            |picture| {
                FLASHES
                    .iter()
                    .any(|flash| (picture.at - flash).abs() < 0.01)
            },
        );
        for offset in offsets {
            // A frame is 33 ms; the check looks for a new picture each millisecond, and its threads
            // wake a little late.
            assert!(
                offset.abs() < 0.010,
                "the picture is {offset:.3} s from its sound"
            );
        }
    }
}
