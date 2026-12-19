//! The call's sounds: the cues the engine gives (`voice_client::sounds`, which decides them as the
//! TypeScript client's `watchCallSounds` does), played through the speaker the call plays
//! through, from the app's recordings (`crate::sounds`), whose repeat gaps they share with the
//! app's other sounds: natively by the call's WebRTC (`WebRtc::play`), so its echo canceller
//! hears them, and on the web by Web Audio, since the browser cancels the echo of everything the
//! page plays.

use crate::sounds::{Sound, may_play};
#[cfg(target_family = "wasm")]
use aspen_client_core::preferences::DeviceChoice;
use voice_client::sounds::SoundCue;

/// The app's sound for `cue`.
fn sound(cue: SoundCue) -> Sound {
    match cue {
        SoundCue::CallJoined => Sound::CallJoined,
        SoundCue::CallLeft => Sound::CallLeft,
        SoundCue::Disconnected => Sound::Disconnected,
        SoundCue::Reconnected => Sound::Reconnected,
        SoundCue::StreamStarted => Sound::StreamStarted,
        SoundCue::TransferAccepted => Sound::TransferAccepted,
        SoundCue::TransferComplete => Sound::TransferComplete,
    }
}

/// Plays `cue` through `webrtc`, unless it played within its repeat gap or two of it already
/// play, as the TypeScript client's `MAX_PLAYING_PER_SOUND` allows. Called on the engine's
/// thread.
#[cfg(native_media)]
pub fn play(webrtc: &aspen_client_webrtc::WebRtc, cue: SoundCue) {
    let sound = sound(cue);
    if !may_play(sound) {
        return;
    }
    match crate::sounds::samples(sound) {
        Ok(samples) => {
            webrtc.play(crate::sounds::number(sound), samples, false);
        }
        Err(reason) => log::warn!("the call's {cue:?} sound cannot be played: {reason}"),
    }
}

/// Plays `cue` to `output`, the call's, unless it played within its repeat gap or two of it
/// already play.
#[cfg(target_family = "wasm")]
pub fn play(output: &DeviceChoice, cue: SoundCue) {
    let sound = sound(cue);
    if may_play(sound) {
        crate::sounds::start(sound, output);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine's gaps between one cue and the next of it are the app's, which the vectors
    /// hold to the TypeScript client's.
    #[test]
    fn each_cue_waits_as_long_as_its_sound() {
        for cue in [
            SoundCue::CallJoined,
            SoundCue::CallLeft,
            SoundCue::Disconnected,
            SoundCue::Reconnected,
            SoundCue::StreamStarted,
            SoundCue::TransferAccepted,
            SoundCue::TransferComplete,
        ] {
            assert_eq!(cue.repeat_gap(), sound(cue).repeat_gap(), "{cue:?}");
        }
    }
}
