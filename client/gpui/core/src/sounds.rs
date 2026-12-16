//! The sounds the app plays of its own (`sounds.ts`): each one's recording, how soon it may play
//! again, how many of one may play at once, and how the speaker that plays them wakes and sleeps
//! (`speakers.ts`). The platform plays them; `spec/notification_vectors.json` holds all of this to
//! the TypeScript client's.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

/// A sound the app plays of its own, each a recording the TypeScript client plays too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sound {
    /// A message or plugin notice telling of itself.
    Chime,
    /// A call ringing the user, looped.
    Ringtone,
    /// The user's call ringing someone, looped under the call.
    DialTone,
    CallJoined,
    CallLeft,
    /// The user's call lost under them, or a deployment's event stream down past its grace.
    Disconnected,
    /// Back after `Disconnected` was heard.
    Reconnected,
    /// Someone in the call, the user included, starts sharing a screen, window, or game.
    StreamStarted,
    /// Someone accepted a file offered in the call, and it has begun to move.
    TransferAccepted,
    /// A file the user sent or received has arrived whole.
    TransferComplete,
}

impl Sound {
    pub const ALL: [Sound; 10] = [
        Sound::Chime,
        Sound::Ringtone,
        Sound::DialTone,
        Sound::CallJoined,
        Sound::CallLeft,
        Sound::Disconnected,
        Sound::Reconnected,
        Sound::StreamStarted,
        Sound::TransferAccepted,
        Sound::TransferComplete,
    ];

    /// Its recording, under the TypeScript client's `src/features/notifications/sounds/`
    /// (`SOUND_FILES`). Those in `aspen-sound-effects-pack/` are the Aspen Sound Effects Pack's,
    /// under CC BY-SA 4.0 rather than the app's licence.
    pub fn file(self) -> &'static str {
        match self {
            Sound::Chime => "aspen-sound-effects-pack/chime.wav",
            Sound::Ringtone => "ringtone.wav",
            Sound::DialTone => "dial-tone.wav",
            Sound::CallJoined => "aspen-sound-effects-pack/call-joined.wav",
            Sound::CallLeft => "aspen-sound-effects-pack/call-left.wav",
            Sound::Disconnected => "aspen-sound-effects-pack/disconnected.wav",
            Sound::Reconnected => "aspen-sound-effects-pack/reconnected.wav",
            Sound::StreamStarted => "aspen-sound-effects-pack/stream-started.wav",
            Sound::TransferAccepted => "aspen-sound-effects-pack/transfer-accepted.wav",
            Sound::TransferComplete => "aspen-sound-effects-pack/transfer-complete.wav",
        }
    }

    /// How soon it may play again; one asked for within it is not played (`REPEAT_GAP_MS`).
    /// Several people joining at once, or several accepting one offer, are heard as one, and a
    /// call and its deployment dropping together are heard lost, and back, once.
    pub fn repeat_gap(self) -> Duration {
        match self {
            Sound::CallJoined
            | Sound::CallLeft
            | Sound::TransferAccepted
            | Sound::TransferComplete => Duration::from_millis(250),
            Sound::Disconnected | Sound::Reconnected => Duration::from_secs(30),
            Sound::Chime | Sound::Ringtone | Sound::DialTone | Sound::StreamStarted => {
                Duration::ZERO
            }
        }
    }
}

/// How many of one sound may play at once; one asked for while that many play is not heard, so a
/// burst of messages or of people joining cannot pile up a din.
pub const MAX_PLAYING_PER_SOUND: usize = 2;

/// How much silence a speaker that took no output for a while plays before its first sound: an
/// output device that sleeps while idle (PipeWire suspends one after five seconds, a sound card's
/// codec powers down, a wireless headset stops sending) drops what it is given while it wakes.
pub const WAKE: Duration = Duration::from_millis(150);

/// How long a speaker stays awake, playing silence, after its last sound ends: sounds in that
/// time start at once, and after it the device may sleep.
pub const KEEP_AWAKE: Duration = Duration::from_secs(10);

/// How long a speaker may take to start before its sound is given up, rather than heard late.
pub const START_LIMIT: Duration = Duration::from_secs(2);

/// How long past its own length a sound may go unfinished before it is counted as ended, so an
/// output that stalled cannot keep its place among [`MAX_PLAYING_PER_SOUND`] or keep the speaker
/// open for good.
pub const END_GRACE: Duration = Duration::from_secs(1);

/// When each sound last played, so one asked for within its [`Sound::repeat_gap`] is not.
#[derive(Debug, Default)]
pub struct RepeatGaps {
    last: HashMap<Sound, i64>,
}

impl RepeatGaps {
    /// Whether `sound` may play at `now_ms`, counting it as played then when it may.
    pub fn take(&mut self, sound: Sound, now_ms: i64) -> bool {
        let gap = i64::try_from(sound.repeat_gap().as_millis()).unwrap_or(i64::MAX);
        if let Some(last) = self.last.get(&sound)
            && now_ms.saturating_sub(*last) < gap
        {
            return false;
        }
        self.last.insert(sound, now_ms);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../../spec/notification_vectors.json"))
            .expect("the vectors parse")
    }

    fn millis(duration: Duration) -> u64 {
        u64::try_from(duration.as_millis()).unwrap()
    }

    #[test]
    fn each_sound_is_the_recording_and_gap_the_vectors_name() {
        let vectors = vectors();
        let listed = vectors["sounds"].as_array().unwrap();
        assert_eq!(listed.len(), Sound::ALL.len(), "every sound is listed");
        for sound in Sound::ALL {
            let name = serde_json::to_value(sound).unwrap();
            let listed = listed
                .iter()
                .find(|listed| listed["sound"] == name)
                .unwrap_or_else(|| panic!("{sound:?} is not in the vectors"));
            assert_eq!(listed["file"], sound.file(), "{sound:?}'s file");
            assert_eq!(
                listed["repeatGapMs"].as_u64(),
                Some(millis(sound.repeat_gap())),
                "{sound:?}'s repeat gap"
            );
        }
    }

    #[test]
    fn the_speaker_wakes_and_sleeps_as_the_vectors_say() {
        let vectors = vectors();
        assert_eq!(
            vectors["maxPlayingPerSound"].as_u64(),
            Some(MAX_PLAYING_PER_SOUND as u64)
        );
        assert_eq!(vectors["wakeMs"].as_u64(), Some(millis(WAKE)));
        assert_eq!(vectors["keepAwakeMs"].as_u64(), Some(millis(KEEP_AWAKE)));
        assert_eq!(vectors["startLimitMs"].as_u64(), Some(millis(START_LIMIT)));
        assert_eq!(vectors["endGraceMs"].as_u64(), Some(millis(END_GRACE)));
    }

    #[test]
    fn a_sound_plays_again_only_past_its_gap() {
        let mut gaps = RepeatGaps::default();
        assert!(gaps.take(Sound::Disconnected, 1_000));
        assert!(!gaps.take(Sound::Disconnected, 30_999));
        assert!(
            gaps.take(Sound::Reconnected, 1_000),
            "each sound counts alone"
        );
        assert!(gaps.take(Sound::Disconnected, 31_000));
        assert!(gaps.take(Sound::Chime, 0));
        assert!(gaps.take(Sound::Chime, 0), "a chime has no gap");
        assert!(gaps.take(Sound::CallJoined, 0));
        assert!(!gaps.take(Sound::CallJoined, 249));
        assert!(gaps.take(Sound::CallJoined, 250));
    }
}
