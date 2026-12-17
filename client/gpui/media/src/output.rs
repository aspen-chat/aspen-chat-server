//! Where a player's sound goes, and the clock it plays by.
//!
//! A player writes its sound into a [`Ring`], stereo at [`RATE`], and a speaker takes it from
//! there as its device asks ([`Ring::pull`]): the WebRTC library's audio device module on Linux,
//! mixed with the call's voices and the app's sounds, or the system's output elsewhere. What the
//! ring has handed over, less what the device still holds, is what has been heard
//! ([`Ring::heard`]), and that is the clock a video's pictures are shown by, so the picture keeps
//! to the sound whatever the device's delay, and waits when the sound waits.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The rate a ring holds sound at, in frames a second: the rate speakers run at, and Opus's.
pub const RATE: u32 = 48_000;

/// How many channels a ring holds: left and right, interleaved.
pub const CHANNELS: usize = 2;

/// How much sound a ring holds ahead of the speaker, at most: enough to ride out a slow read or
/// decode, little enough that a seek or a pause is not long in coming.
pub const AHEAD: Duration = Duration::from_millis(500);

/// A speaker a ring plays through, as the app's build has it. It takes the ring's sound with
/// [`Ring::pull`], saying there how long the device holds what it takes, so the clock keeps to
/// what is heard rather than to what was taken.
pub trait Speaker: Send + Sync {
    /// Starts the device pulling from the ring, waking it where it sleeps, or lets it stop once
    /// nothing else plays through it.
    fn set_active(&self, active: bool);
}

/// A player's sound on its way to a speaker, and the clock of what has been heard.
#[derive(Default)]
pub struct Ring {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Interleaved stereo at [`RATE`], waiting for the device.
    queue: VecDeque<f32>,
    playing: bool,
    gain: f32,
    /// Frames the device has taken since the last flush.
    taken: u64,
    /// The last pull that took sound: when, and how many frames had been taken before it, so
    /// the frame after those is heard the device's delay after then. A pull that takes nothing
    /// leaves it, as what was taken before plays on.
    anchor: Option<(Instant, u64)>,
    /// When the device last pulled, whether or not it took anything.
    last_pull: Option<Instant>,
    /// How many frames taken are still held by the device, unheard.
    delay_frames: f64,
    /// The last answer of `heard`, below which it never goes until a flush.
    heard: f64,
    /// Where between two of the ring's frames the device's next frame falls, where the device
    /// runs at another rate.
    phase: f64,
}

impl Ring {
    pub fn new() -> Ring {
        Ring {
            state: Mutex::new(State {
                gain: 1.0,
                ..State::default()
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        // A panic while holding the lock left nothing half done that matters to a later pull.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Adds interleaved stereo at [`RATE`]; answers how many frames it took, fewer than given
    /// once [`AHEAD`] is queued.
    pub fn write(&self, samples: &[f32]) -> usize {
        let mut state = self.state();
        let room = frames_in(AHEAD).saturating_sub(state.queue.len() / CHANNELS);
        let frames = (samples.len() / CHANNELS).min(room);
        state.queue.extend(&samples[..frames * CHANNELS]);
        frames
    }

    /// How many frames could be written now.
    pub fn room(&self) -> usize {
        frames_in(AHEAD).saturating_sub(self.state().queue.len() / CHANNELS)
    }

    /// How many frames wait for the device.
    pub fn queued(&self) -> usize {
        self.state().queue.len() / CHANNELS
    }

    /// Whether the device may take from the ring; while it may not, it is handed silence and the
    /// clock stops once what the device holds has been heard.
    pub fn set_playing(&self, playing: bool) {
        self.state().playing = playing;
    }

    /// The level sound is played at, from 0 to 1.
    pub fn set_gain(&self, gain: f32) {
        self.state().gain = gain.clamp(0.0, 1.0);
    }

    /// Drops what is queued and starts the clock again from nothing, as after a seek.
    pub fn flush(&self) {
        let mut state = self.state();
        state.queue.clear();
        state.taken = 0;
        state.anchor = None;
        state.heard = 0.0;
        state.phase = 0.0;
    }

    /// Whether everything written has been heard: nothing queued, and the device has played out
    /// what it took, at `now`.
    pub fn drained(&self, now: Instant) -> bool {
        let taken = {
            let state = self.state();
            if !state.queue.is_empty() {
                return false;
            }
            state.taken
        };
        self.heard(now) >= taken as f64
    }

    /// When the device last pulled from the ring, whether or not it took sound.
    pub fn last_pull(&self) -> Option<Instant> {
        self.state().last_pull
    }

    /// How many of the ring's frames have been heard since the last flush, at `now`: those the
    /// device took, less those it still holds, carried forward by the time since it last took
    /// some, as a device takes a stretch at a time and plays it out between. It never goes back,
    /// and never past what the device took.
    pub fn heard(&self, now: Instant) -> f64 {
        let mut state = self.state();
        let Some((at, before)) = state.anchor else {
            return state.heard;
        };
        let since = now.saturating_duration_since(at).as_secs_f64() * f64::from(RATE);
        let heard = (before as f64 + since - state.delay_frames).clamp(0.0, state.taken as f64);
        state.heard = state.heard.max(heard);
        state.heard
    }

    /// Fills `out`, interleaved in `channels` at `rate`, with what is next, at the ring's gain,
    /// and silence for what is not there; called on the device's own thread as it asks for
    /// sound. `delay`, where the device says it, is how long what it takes now is held before it
    /// is heard. Answers whether any sound was handed over.
    pub fn pull(
        &self,
        out: &mut [f32],
        channels: usize,
        rate: u32,
        delay: Option<Duration>,
    ) -> bool {
        out.fill(0.0);
        let mut state = self.state();
        let now = Instant::now();
        if let Some(delay) = delay {
            state.delay_frames = delay.as_secs_f64() * f64::from(RATE);
        }
        let taken = state.taken;
        state.last_pull = Some(now);
        if !state.playing || channels == 0 || rate == 0 || state.queue.is_empty() {
            return false;
        }
        let frames = out.len() / channels;
        let gain = state.gain;
        let step = f64::from(RATE) / f64::from(rate);
        let mut handed = false;
        for frame in 0..frames {
            let at = state.phase as usize;
            if (at + 1) * CHANNELS > state.queue.len() {
                break;
            }
            let fraction = (state.phase - at as f64) as f32;
            let mut sides = [0.0f32; CHANNELS];
            for (side, value) in sides.iter_mut().enumerate() {
                let here = state.queue[at * CHANNELS + side];
                let next = state
                    .queue
                    .get((at + 1) * CHANNELS + side)
                    .copied()
                    .unwrap_or(here);
                *value = (here + (next - here) * fraction) * gain;
            }
            let into = &mut out[frame * channels..(frame + 1) * channels];
            match channels {
                1 => into[0] = (sides[0] + sides[1]) * 0.5,
                _ => {
                    into[0] = sides[0];
                    into[1] = sides[1];
                }
            }
            handed = true;
            state.phase += step;
        }
        let whole = (state.phase as usize).min(state.queue.len() / CHANNELS);
        state.queue.drain(..whole * CHANNELS);
        state.phase -= whole as f64;
        state.taken += whole as u64;
        if handed {
            state.anchor = Some((now, taken));
        }
        handed
    }
}

/// How many of a ring's frames last `duration`.
pub fn frames_in(duration: Duration) -> usize {
    (duration.as_secs_f64() * f64::from(RATE)) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|at| [at as f32, -(at as f32)])
            .collect()
    }

    #[test]
    fn a_pull_hands_over_what_was_written_in_order() {
        let ring = Ring::new();
        ring.set_playing(true);
        assert_eq!(ring.write(&tone(480)), 480);
        let mut out = vec![0.0; 960];
        assert!(ring.pull(&mut out, 2, RATE, None));
        assert_eq!(out, tone(480));
        assert_eq!(ring.queued(), 0);
    }

    #[test]
    fn a_paused_ring_hands_over_silence_and_keeps_its_sound() {
        let ring = Ring::new();
        ring.write(&tone(480));
        let mut out = vec![1.0; 960];
        assert!(!ring.pull(&mut out, 2, RATE, None));
        assert!(out.iter().all(|sample| *sample == 0.0));
        assert_eq!(ring.queued(), 480);
    }

    #[test]
    fn writing_stops_once_the_ring_is_full() {
        let ring = Ring::new();
        let full = frames_in(AHEAD);
        assert_eq!(ring.write(&tone(full + 100)), full);
        assert_eq!(ring.room(), 0);
    }

    #[test]
    fn what_is_heard_is_what_was_taken_less_the_devices_delay() {
        let ring = Ring::new();
        ring.set_playing(true);
        ring.write(&tone(4800));
        let mut out = vec![0.0; 960];
        ring.pull(&mut out, 2, RATE, Some(Duration::from_millis(5)));
        ring.pull(&mut out, 2, RATE, Some(Duration::from_millis(5)));
        let now = ring.last_pull().unwrap();
        // 960 frames taken, the last 480 at `now`, 240 of them still in the device.
        assert_eq!(ring.heard(now), 480.0 - 240.0);
        let later = now + Duration::from_millis(5);
        assert!((ring.heard(later) - 480.0).abs() < 1.0);
        // Never past what was taken.
        assert_eq!(ring.heard(now + Duration::from_secs(1)), 960.0);
        // Never back, even when asked of an earlier moment.
        assert_eq!(ring.heard(now), 960.0);
    }

    #[test]
    fn a_flush_starts_the_clock_again() {
        let ring = Ring::new();
        ring.set_playing(true);
        ring.write(&tone(4800));
        let mut out = vec![0.0; 960];
        ring.pull(&mut out, 2, RATE, None);
        ring.flush();
        assert_eq!(ring.heard(Instant::now()), 0.0);
        assert_eq!(ring.queued(), 0);
    }

    #[test]
    fn a_device_at_another_rate_takes_the_ring_at_its_own() {
        let ring = Ring::new();
        ring.set_playing(true);
        ring.write(&tone(4800));
        // 10 ms at 16 kHz, mono: 160 frames, a third of the ring's step each.
        let mut out = vec![0.0; 160];
        ring.pull(&mut out, 1, 16_000, None);
        assert_eq!(ring.queued(), 4800 - 480);
        // Left and right are opposite, so mono is silent.
        assert!(out.iter().all(|sample| sample.abs() < 1e-3));
    }

    #[test]
    fn gain_scales_what_is_handed_over() {
        let ring = Ring::new();
        ring.set_playing(true);
        ring.set_gain(0.5);
        ring.write(&[1.0, 1.0]);
        let mut out = vec![0.0; 2];
        ring.pull(&mut out, 2, RATE, None);
        assert_eq!(out, [0.5, 0.5]);
    }
}
