//! The call's sounds: the cues the engine gives (`voice_client::sounds`, which decides them as the
//! TypeScript client's `watchCallSounds` does), and the ringtone and dial tone a DM's call loops
//! (`calls::rings`), each played from the recording the TypeScript client plays for it
//! (`SOUND_FILES` in `sounds.ts`), through the speakers the call plays through
//! (`WebRtc::play`). The recordings are read once, the first time any is played.

use aspen_client_webrtc::{Playing, WebRtc};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::OnceLock;
use voice_client::sounds::SoundCue;

/// The rate and channels `WebRtc::play` takes, which every recording is made at.
const RATE: u32 = 48_000;

macro_rules! recording {
    ($file:literal) => {
        include_bytes!(concat!(
            "../../../../packages/app/src/features/notifications/sounds/",
            $file
        ))
    };
}

/// A sound played until it is stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Looped {
    /// A call ringing the user.
    Ringtone,
    /// The user's call ringing someone, under the call.
    DialTone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Sound {
    Cue(SoundCue),
    Looped(Looped),
}

/// The recording of `sound`, as the TypeScript client's `SOUND_FILES` names it.
fn recording(sound: Sound) -> &'static [u8] {
    match sound {
        Sound::Cue(SoundCue::CallJoined) => recording!("aspen-sound-effects-pack/call-joined.wav"),
        Sound::Cue(SoundCue::CallLeft) => recording!("aspen-sound-effects-pack/call-left.wav"),
        Sound::Cue(SoundCue::Disconnected) => {
            recording!("aspen-sound-effects-pack/disconnected.wav")
        }
        Sound::Cue(SoundCue::Reconnected) => recording!("aspen-sound-effects-pack/reconnected.wav"),
        Sound::Cue(SoundCue::StreamStarted) => {
            recording!("aspen-sound-effects-pack/stream-started.wav")
        }
        Sound::Cue(SoundCue::TransferAccepted) => {
            recording!("aspen-sound-effects-pack/transfer-accepted.wav")
        }
        Sound::Cue(SoundCue::TransferComplete) => {
            recording!("aspen-sound-effects-pack/transfer-complete.wav")
        }
        Sound::Looped(Looped::Ringtone) => recording!("ringtone.wav"),
        Sound::Looped(Looped::DialTone) => recording!("dial-tone.wav"),
    }
}

/// Every sound, in `recording`'s order.
const SOUNDS: [Sound; 9] = [
    Sound::Cue(SoundCue::CallJoined),
    Sound::Cue(SoundCue::CallLeft),
    Sound::Cue(SoundCue::Disconnected),
    Sound::Cue(SoundCue::Reconnected),
    Sound::Cue(SoundCue::StreamStarted),
    Sound::Cue(SoundCue::TransferAccepted),
    Sound::Cue(SoundCue::TransferComplete),
    Sound::Looped(Looped::Ringtone),
    Sound::Looped(Looped::DialTone),
];

/// Each sound's samples, or why its recording cannot be played, read the first time any is.
fn samples(sound: Sound) -> Result<&'static [i16], &'static str> {
    static DECODED: OnceLock<HashMap<Sound, Result<Vec<i16>, String>>> = OnceLock::new();
    let decoded = DECODED.get_or_init(|| {
        SOUNDS
            .into_iter()
            .map(|sound| (sound, decode(recording(sound))))
            .collect()
    });
    match decoded.get(&sound) {
        Some(Ok(samples)) => Ok(samples),
        Some(Err(reason)) => Err(reason),
        None => Err("it is not among the sounds read"),
    }
}

/// A recording's samples: 16-bit mono at [`RATE`], as every cue is recorded, or why not.
fn decode(wav: &[u8]) -> Result<Vec<i16>, String> {
    let reader = hound::WavReader::new(Cursor::new(wav)).map_err(|error| error.to_string())?;
    let spec = reader.spec();
    if spec.channels != 1
        || spec.sample_rate != RATE
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
    {
        return Err(format!(
            "a recording is {spec:?}, not 16-bit mono at {RATE} Hz"
        ));
    }
    reader
        .into_samples::<i16>()
        .collect::<Result<_, _>>()
        .map_err(|error| error.to_string())
}

/// Plays `cue` through `webrtc`, unless two of it already play, as the TypeScript client's
/// `MAX_PLAYING_PER_SOUND` allows.
pub fn play(webrtc: &WebRtc, cue: SoundCue) {
    let sound = Sound::Cue(cue);
    match samples(sound) {
        Ok(samples) => {
            webrtc.play(number(sound), samples, false);
        }
        Err(reason) => log::warn!("the call's {cue:?} sound cannot be played: {reason}"),
    }
}

/// Plays `looped` through `webrtc` over and over until `WebRtc::stop_playing` is given what this
/// answers; `None` when it could not start.
pub fn play_looped(webrtc: &WebRtc, looped: Looped) -> Option<Playing> {
    let sound = Sound::Looped(looped);
    match samples(sound) {
        Ok(samples) => webrtc.play(number(sound), samples, true),
        Err(reason) => {
            log::warn!("the {looped:?} cannot be played: {reason}");
            None
        }
    }
}

/// The number `WebRtc::play` knows `sound` by, which no other sound shares: its place in
/// [`SOUNDS`].
fn number(sound: Sound) -> u32 {
    let place = SOUNDS
        .iter()
        .position(|each| *each == sound)
        .unwrap_or(SOUNDS.len());
    u32::try_from(place).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_has_a_recording_it_can_play() {
        for sound in SOUNDS {
            let samples = samples(sound).expect("the recording decodes");
            assert!(!samples.is_empty(), "{sound:?}'s recording is empty");
        }
    }
}
