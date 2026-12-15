//! The call's sounds: the cues the engine gives (`voice_client::sounds`, which decides them as the
//! TypeScript client's `watchCallSounds` does), each played from the recording the TypeScript
//! client plays for it (`SOUND_FILES` in `sounds.ts`), through the speakers the call plays
//! through (`WebRtc::play`). The recordings are read once, the first time a cue is given.

use aspen_client_webrtc::WebRtc;
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::OnceLock;
use voice_client::sounds::SoundCue;

/// The rate and channels `WebRtc::play` takes, which every recording is made at.
const RATE: u32 = 48_000;

macro_rules! recording {
    ($file:literal) => {
        include_bytes!(concat!(
            "../../../../packages/app/src/features/notifications/sounds/aspen-sound-effects-pack/",
            $file
        ))
    };
}

/// The recording of `cue`, as the TypeScript client's `SOUND_FILES` names it.
fn recording(cue: SoundCue) -> &'static [u8] {
    match cue {
        SoundCue::CallJoined => recording!("call-joined.wav"),
        SoundCue::CallLeft => recording!("call-left.wav"),
        SoundCue::Disconnected => recording!("disconnected.wav"),
        SoundCue::Reconnected => recording!("reconnected.wav"),
        SoundCue::StreamStarted => recording!("stream-started.wav"),
        SoundCue::TransferAccepted => recording!("transfer-accepted.wav"),
        SoundCue::TransferComplete => recording!("transfer-complete.wav"),
    }
}

/// Every cue, in `recording`'s order.
const CUES: [SoundCue; 7] = [
    SoundCue::CallJoined,
    SoundCue::CallLeft,
    SoundCue::Disconnected,
    SoundCue::Reconnected,
    SoundCue::StreamStarted,
    SoundCue::TransferAccepted,
    SoundCue::TransferComplete,
];

/// Each cue's samples, or why its recording cannot be played, read the first time any is.
fn samples(cue: SoundCue) -> Result<&'static [i16], &'static str> {
    static DECODED: OnceLock<HashMap<SoundCue, Result<Vec<i16>, String>>> = OnceLock::new();
    let decoded = DECODED.get_or_init(|| {
        CUES.into_iter()
            .map(|cue| (cue, decode(recording(cue))))
            .collect()
    });
    match decoded.get(&cue) {
        Some(Ok(samples)) => Ok(samples),
        Some(Err(reason)) => Err(reason),
        None => Err("it is not among the cues read"),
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
    match samples(cue) {
        Ok(samples) => {
            webrtc.play(number(cue), samples, false);
        }
        Err(reason) => log::warn!("the call's {cue:?} sound cannot be played: {reason}"),
    }
}

/// The number `WebRtc::play` knows `cue` by, which no other cue shares: its place in [`CUES`].
fn number(cue: SoundCue) -> u32 {
    let place = CUES
        .iter()
        .position(|each| *each == cue)
        .unwrap_or(CUES.len());
    u32::try_from(place).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cue_has_a_recording_it_can_play() {
        for cue in CUES {
            let samples = samples(cue).expect("the recording decodes");
            assert!(!samples.is_empty(), "{cue:?}'s recording is empty");
        }
    }
}
