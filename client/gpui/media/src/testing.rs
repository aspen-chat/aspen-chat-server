//! What the checks of players play through, here and in the crates that hand a player its
//! decoders (feature `testing`): the fixture files (`tests/fixtures/make.sh`) held in memory as
//! storage, a speaker that takes sound a stretch at a time as a device does and notes when what
//! it took is heard, decoders that make a grey picture of every packet, and the measure of how
//! far each picture at a flash is from the beep beside it.

use crate::output::{CHANNELS, RATE, Ring, Speaker};
use crate::player::{OpenSpeaker, Options, Player, State, Status};
use crate::probe::{Opened, open};
use crate::source::{Answer, Failure, Fetch, RemoteFile};
use crate::video::{Color, Image, Planes, VideoDecoder, VideoDecoders};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use symphonia::core::codecs::video::VideoCodecParameters;

/// Storage held in memory, answering ranges as storage does, and noting each range asked.
pub struct Memory {
    pub bytes: Vec<u8>,
    /// Whether it answers a range with the range, rather than with the whole file.
    pub ranges: bool,
    pub asked: Mutex<Vec<(u64, Option<u64>)>>,
}

impl Memory {
    pub fn new(bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Memory {
            bytes,
            ranges: true,
            asked: Mutex::new(Vec::new()),
        })
    }
}

impl Fetch for Memory {
    fn read(&self, _: &str, start: u64, end: Option<u64>, max: usize) -> Result<Answer, Failure> {
        self.asked.lock().unwrap().push((start, end));
        let length = self.bytes.len() as u64;
        if !self.ranges {
            return Ok(Answer {
                bytes: self.bytes[..self.bytes.len().min(max)].to_vec(),
                length: Some(length),
                whole: true,
            });
        }
        let end = end.unwrap_or(length).min(length);
        Ok(Answer {
            bytes: self.bytes[start as usize..end as usize].to_vec(),
            length: Some(length),
            whole: false,
        })
    }
}

/// The bytes of the fixture `name`.
pub fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

pub fn open_fixture(name: &str) -> Opened {
    let file = RemoteFile::open(Memory::new(fixture(name)), name, Arc::default()).unwrap();
    open(file, None).unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// A stretch of what a [`speaker`] played: when its first frame is heard, its loudest sample,
/// and the first of its frames past a beep's level.
#[derive(Debug, Clone, Copy)]
pub struct Heard {
    pub at: Instant,
    pub peak: f32,
    pub loud_from: Option<usize>,
}

/// The level past which a beep of the `sync-*` fixtures, at 0.8 of full scale, is heard.
const LOUD: f32 = 0.1;

struct FakeSpeaker {
    stop: Arc<AtomicBool>,
}

impl Speaker for FakeSpeaker {
    fn set_active(&self, _: bool) {}
}

impl Drop for FakeSpeaker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// A speaker taking 10 ms at a time that holds what it takes for `delay` before it is heard,
/// noting each stretch into `heard`.
pub fn speaker(delay: Duration, heard: Arc<Mutex<Vec<Heard>>>) -> OpenSpeaker {
    Arc::new(move |ring: Arc<Ring>| {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let heard = heard.clone();
        std::thread::spawn(move || {
            let mut block = vec![0.0f32; 480 * CHANNELS];
            let start = Instant::now();
            let mut pulls = 0u32;
            while !thread_stop.load(Ordering::Acquire) {
                pulls += 1;
                let due = start + Duration::from_millis(10) * pulls;
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                ring.pull(&mut block, CHANNELS, RATE, Some(delay));
                let peak = block
                    .iter()
                    .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
                let loud_from = block
                    .chunks(CHANNELS)
                    .position(|frame| frame[0].abs() > LOUD);
                heard.lock().unwrap().push(Heard {
                    at: Instant::now() + delay,
                    peak,
                    loud_from,
                });
            }
        });
        Some(Box::new(FakeSpeaker { stop }) as Box<dyn Speaker>)
    })
}

/// Decoders that make a small grey picture of every packet, stamped as the packet is.
pub struct GreyDecoders;

struct GreyDecoder;

impl VideoDecoder for GreyDecoder {
    fn decode(&mut self, _: &[u8], pts: i64) -> Result<Vec<Image>, String> {
        Ok(vec![Image {
            pts,
            width: 4,
            height: 4,
            planes: Planes::I420 {
                y: vec![128; 16],
                y_stride: 4,
                u: vec![128; 4],
                u_stride: 2,
                v: vec![128; 4],
                v_stride: 2,
            },
            color: Color::guessed(4),
        }])
    }

    fn flush(&mut self) -> Vec<Image> {
        Vec::new()
    }

    fn reset(&mut self) {}
}

impl VideoDecoders for GreyDecoders {
    fn open(&self, _: &VideoCodecParameters) -> Result<Box<dyn VideoDecoder>, String> {
        Ok(Box::new(GreyDecoder))
    }
}

/// A player of a fixture, held in memory, drawing in the fixtures' own size.
pub fn fixture_player(
    name: &str,
    speaker: Option<OpenSpeaker>,
    decoders: Arc<dyn VideoDecoders>,
) -> Player {
    Player::open(Options {
        fetch: Memory::new(fixture(name)),
        url: name.into(),
        content_type: None,
        speaker,
        decoders,
        notify: Arc::new(|| {}),
        room: (64, 48),
        gain: 1.0,
    })
}

/// Waits until `player`'s status is `wanted`, for at most `limit`.
pub fn wait_for(player: &Player, limit: Duration, wanted: impl Fn(&Status) -> bool) -> State {
    let deadline = Instant::now() + limit;
    loop {
        let state = player.state();
        if wanted(&state.status) || Instant::now() > deadline {
            return state;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Waits for `player` to open, for at most five seconds.
pub fn opened(player: &Player) -> State {
    wait_for(player, Duration::from_secs(5), |status| {
        !matches!(status, Status::Opening)
    })
}

/// When each beep was heard, from a [`speaker`]'s notes: the first loud frame of each stretch
/// whose sound rises past a beep's level after a quiet one.
pub fn beeps(heard: &[Heard]) -> Vec<Instant> {
    let mut onsets = Vec::new();
    let mut quiet = true;
    for stretch in heard {
        if let (true, Some(frame)) = (quiet, stretch.loud_from) {
            onsets.push(stretch.at + Duration::from_secs_f64(frame as f64 / f64::from(RATE)));
        }
        quiet = stretch.peak < LOUD / 2.0;
    }
    onsets
}

/// The flashes of the `sync-*` fixtures: a white picture and a beep, together, at each of these
/// seconds.
pub const FLASHES: [f64; 3] = [0.5, 1.5, 2.5];

/// Plays the `sync-*` fixture `name` through `decoders`, to a speaker holding its sound for
/// `delay`, and answers how far each flash's picture was shown from its beep being heard, in
/// seconds, the picture late where positive. `is_flash` tells a flash's picture from the rest.
/// Panics where the flashes were not all both seen and heard.
pub fn sync_offsets(
    name: &str,
    decoders: Arc<dyn VideoDecoders>,
    delay: Duration,
    is_flash: impl Fn(&crate::frame::Picture) -> bool,
) -> Vec<f64> {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let player = fixture_player(name, Some(speaker(delay, heard.clone())), decoders);
    let state = opened(&player);
    assert_eq!(state.status, Status::Paused, "{name}");
    player.play();
    let mut shown = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut last = None;
    while Instant::now() < deadline && !matches!(player.state().status, Status::Ended) {
        let now = Instant::now();
        if let Some(picture) = player.picture(now) {
            if last != Some(picture.at) && is_flash(&picture) {
                shown.push(now);
            }
            last = Some(picture.at);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let beeps = beeps(&heard.lock().unwrap());
    assert_eq!(shown.len(), FLASHES.len(), "{name}: flashes seen {shown:?}");
    assert_eq!(beeps.len(), FLASHES.len(), "{name}: beeps heard {beeps:?}");
    shown
        .iter()
        .zip(&beeps)
        .map(|(picture, beep)| {
            if picture > beep {
                picture.duration_since(*beep).as_secs_f64()
            } else {
                -beep.duration_since(*picture).as_secs_f64()
            }
        })
        .collect()
}

/// Whether a picture is mostly white, as a flash of the `sync-*` fixtures is.
pub fn is_white(picture: &crate::frame::Picture) -> bool {
    let pixels = picture.bgra.len() / 4;
    let bright = picture
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[..3].iter().all(|&channel| channel > 200))
        .count();
    pixels > 0 && bright * 10 > pixels * 9
}
