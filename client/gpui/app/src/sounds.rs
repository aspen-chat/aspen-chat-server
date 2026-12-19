//! The sounds the app plays (`sounds.ts`): each one's recording, the TypeScript client's own
//! file (`Sound::file`), read once; how soon one may play again, held across every account and
//! deployment and the call's own cues alike (`Sound::repeat_gap`), so a call and its deployment
//! dropping together are heard once; and the speaker they play through.
//!
//! On the desktops a sound plays through a WebRTC factory's cues (`WebRtc::play`), the path the
//! call's own sounds take: through the joined call's own while it plays to the speaker the sound
//! is for, so its echo canceller hears the sound and takes it out of what the microphone sends,
//! and otherwise through a factory kept for these sounds alone, whose playout runs only while
//! they play (`aspen_client_core::sounds::KEEP_AWAKE`). On the web a sound plays through Web
//! Audio, a call's own cues and rings among them, to the speaker chosen where the browser can be
//! told one: the browser cancels the echo of everything the page plays, so a sound need not go
//! through the call. The phones' builds play none yet.
//!
//! The media players' sound (`crate::players`) plays to the voice chat's speaker
//! ([`media_output`]). On the desktops it takes the same path, as a stream mixed into the cues
//! (`WebRtc::media_speaker`): through the joined call's factory while the call plays there, and
//! otherwise through a factory kept for the players. On the web each player's own element is sent
//! there ([`route`]).

use aspen_client_core::preferences::{AUDIO_OUTPUT, DeviceChoice, NOTIFICATION_OUTPUT};
use aspen_client_core::sounds::RepeatGaps;
pub use aspen_client_core::sounds::Sound;
use aspen_client_core::sync::Sync;
use gpui_kit::App;
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Mutex, OnceLock, PoisonError};

/// Whether this build lets the user choose the speaker notification sounds play through: wherever
/// the calls it makes let one be chosen.
pub const CHOOSES_SPEAKER: bool = crate::calls::CAPABILITIES.audio_device_choice;

/// The rate every recording is made at, which `WebRtc::play` takes.
const RATE: u32 = 48_000;

macro_rules! recording {
    ($file:literal) => {
        include_bytes!(concat!(
            "../../../packages/app/src/features/notifications/sounds/",
            $file
        ))
    };
}

/// `sound`'s recording, the file `Sound::file` names (`a_recording_is_the_file_its_sound_names`
/// holds the two together).
fn recording(sound: Sound) -> &'static [u8] {
    match sound {
        Sound::Chime => recording!("aspen-sound-effects-pack/chime.wav"),
        Sound::Ringtone => recording!("ringtone.wav"),
        Sound::DialTone => recording!("dial-tone.wav"),
        Sound::CallJoined => recording!("aspen-sound-effects-pack/call-joined.wav"),
        Sound::CallLeft => recording!("aspen-sound-effects-pack/call-left.wav"),
        Sound::Disconnected => recording!("aspen-sound-effects-pack/disconnected.wav"),
        Sound::Reconnected => recording!("aspen-sound-effects-pack/reconnected.wav"),
        Sound::StreamStarted => recording!("aspen-sound-effects-pack/stream-started.wav"),
        Sound::TransferAccepted => recording!("aspen-sound-effects-pack/transfer-accepted.wav"),
        Sound::TransferComplete => recording!("aspen-sound-effects-pack/transfer-complete.wav"),
    }
}

/// `sound`'s samples, or why its recording cannot be played; every recording is read the first
/// time any is.
pub(crate) fn samples(sound: Sound) -> Result<&'static [i16], &'static str> {
    static DECODED: OnceLock<HashMap<Sound, Result<Vec<i16>, String>>> = OnceLock::new();
    let decoded = DECODED.get_or_init(|| {
        Sound::ALL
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

/// A recording's samples: 16-bit mono at [`RATE`], as every one is recorded, or why not.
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

/// Whether `sound` may play now, counting it as played when it may: not when it played less
/// than its `Sound::repeat_gap` ago, through whichever speaker.
pub(crate) fn may_play(sound: Sound) -> bool {
    static GAPS: Mutex<Option<RepeatGaps>> = Mutex::new(None);
    GAPS.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(RepeatGaps::default)
        .take(sound, now_ms())
}

/// Milliseconds on a clock that only moves forward, from whenever it was first read.
#[cfg(not(target_family = "wasm"))]
fn now_ms() -> i64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    let elapsed = START.get_or_init(std::time::Instant::now).elapsed();
    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
}

#[cfg(target_family = "wasm")]
fn now_ms() -> i64 {
    js_sys::Date::now() as i64
}

/// The speaker notification sounds play through, as `sync`'s preferences choose: the voice
/// chat's unless one of their own is chosen (`notificationOutputDevice`).
pub fn notification_output(sync: &Sync) -> DeviceChoice {
    let preferences = sync.preferences();
    preferences
        .device(&NOTIFICATION_OUTPUT)
        .resolve(&preferences.device(&AUDIO_OUTPUT))
}

/// The speaker calls play through, and media players with them.
#[cfg(calls)]
pub fn media_output(sync: &Sync) -> DeviceChoice {
    sync.preferences().device(&AUDIO_OUTPUT)
}

/// Plays `sound` once through `output`, unless it played within its repeat gap; a sound the
/// speaker cannot play is not heard, and the log says why.
pub fn play(sound: Sound, output: &DeviceChoice, cx: &mut App) {
    if may_play(sound) {
        speaker::play(sound, output, cx);
    }
}

#[cfg(calls)]
pub(crate) use speaker::{Looping, start_loop};

#[cfg(native_media)]
pub(crate) use speaker::{CallSpeaker, loop_on, media_speaker};

#[cfg(target_family = "wasm")]
pub(crate) use web_speaker::{can_choose_speaker, ended, route, start};

/// The desktops' speaker: a WebRTC factory's cues.
#[cfg(native_media)]
mod speaker {
    use super::{Sound, samples};
    use crate::calls::live::{CallAudio, chosen};
    use aspen_client_core::preferences::DeviceChoice;
    use aspen_client_media::output::Ring;
    use aspen_client_media::player::OpenSpeaker;
    use aspen_client_webrtc::{Audio, H264Library, Playing, VideoCodecs, WebRtc};
    use gpui_kit::{App, Global};
    use std::sync::{Arc, Mutex, PoisonError, Weak};

    /// The codecs of a factory that only plays sound, which makes no connection to offer them on.
    fn no_video() -> VideoCodecs {
        VideoCodecs::All(H264Library::default())
    }

    /// The joined call's WebRTC and the speaker it plays to, while the user is in a call, which
    /// the call keeps (`Calls::follow_speaker`); held weakly, so a call whose account went
    /// without leaving it is not played through.
    #[derive(Default)]
    pub(crate) struct CallSpeaker(pub(crate) Option<(Weak<WebRtc>, DeviceChoice)>);

    impl Global for CallSpeaker {}

    /// The factory these sounds play through outside a call, made with the first, and the
    /// speaker it was last moved to.
    #[derive(Default)]
    struct OwnSpeaker {
        webrtc: Option<Arc<WebRtc>>,
        output: Option<DeviceChoice>,
    }

    impl Global for OwnSpeaker {}

    /// A sound playing until it is stopped.
    pub struct Looping {
        webrtc: Arc<WebRtc>,
        playing: Playing,
    }

    impl Looping {
        pub fn stop(self) {
            self.webrtc.stop_playing(self.playing);
        }
    }

    /// The factory that plays to `output`: the joined call's while it plays there, so the
    /// call's echo canceller hears what it plays, and else the one kept for these sounds.
    fn speaker(output: &DeviceChoice, cx: &mut App) -> Result<Arc<WebRtc>, String> {
        if let Some((webrtc, call_output)) = &cx.default_global::<CallSpeaker>().0
            && call_output == output
            && let Some(webrtc) = webrtc.upgrade()
        {
            return Ok(webrtc);
        }
        let audio = cx
            .try_global::<CallAudio>()
            .map_or(Audio::System, |audio| audio.0.clone());
        let own = cx.default_global::<OwnSpeaker>();
        let webrtc = match &own.webrtc {
            Some(webrtc) => webrtc.clone(),
            None => {
                let webrtc = WebRtc::new(audio, crate::calls::engine::speaker(), no_video())?;
                own.webrtc = Some(webrtc.clone());
                webrtc
            }
        };
        if own.output.as_ref() != Some(output) {
            let index = chosen(output, &webrtc.devices(false)).map(|device| device.index);
            if !webrtc.use_device(false, index) {
                log::warn!("the audio device module refused speaker {index:?} for sounds");
            }
            own.output = Some(output.clone());
        }
        Ok(webrtc)
    }

    /// The factory media players' sound plays through outside a call, made when the first
    /// player opens, and the speaker it was last moved to. Players open on threads of their own,
    /// so it is held here rather than in a global of the app's. It is not the notification
    /// sounds' factory, which plays to a speaker of its own choosing.
    static OWN_MEDIA: Mutex<Option<(Arc<WebRtc>, DeviceChoice)>> = Mutex::new(None);

    /// What opens a media player's speaker on `output`: the joined call's while it plays there,
    /// so its echo canceller hears the player and the call does not send it, and otherwise the
    /// factory kept for players ([`OWN_MEDIA`]), made and moved to `output` on the player's
    /// thread as it opens.
    pub(crate) fn media_speaker(output: &DeviceChoice, cx: &App) -> OpenSpeaker {
        if let Some((webrtc, call_output)) = cx
            .try_global::<CallSpeaker>()
            .and_then(|speaker| speaker.0.as_ref())
            && call_output == output
            && let Some(webrtc) = webrtc.upgrade()
        {
            return webrtc.media_speaker();
        }
        let audio = cx
            .try_global::<CallAudio>()
            .map_or(Audio::System, |audio| audio.0.clone());
        let output = output.clone();
        Arc::new(move |ring: Arc<Ring>| {
            let webrtc = own_media(&audio, &output)?;
            (webrtc.media_speaker())(ring)
        })
    }

    fn own_media(audio: &Audio, output: &DeviceChoice) -> Option<Arc<WebRtc>> {
        let mut own = OWN_MEDIA.lock().unwrap_or_else(PoisonError::into_inner);
        let webrtc = match &*own {
            Some((webrtc, _)) => webrtc.clone(),
            None => match WebRtc::new(audio.clone(), crate::calls::engine::speaker(), no_video()) {
                Ok(webrtc) => webrtc,
                Err(reason) => {
                    log::warn!("media players have no speaker: {reason}");
                    return None;
                }
            },
        };
        if own.as_ref().map(|(_, at)| at) != Some(output) {
            let index = chosen(output, &webrtc.devices(false)).map(|device| device.index);
            if !webrtc.use_device(false, index) {
                log::warn!("the audio device module refused speaker {index:?} for media");
            }
        }
        *own = Some((webrtc.clone(), output.clone()));
        Some(webrtc)
    }

    pub fn play(sound: Sound, output: &DeviceChoice, cx: &mut App) {
        let played = samples(sound).map_err(str::to_owned).and_then(|samples| {
            speaker(output, cx).map(|webrtc| webrtc.play(super::number(sound), samples, false))
        });
        if let Err(reason) = played {
            log::warn!("the {sound:?} sound cannot be played: {reason}");
        }
    }

    /// Plays `sound` through `output` over and over until what this answers is stopped; `None`
    /// when it could not start.
    pub(crate) fn start_loop(sound: Sound, output: &DeviceChoice, cx: &mut App) -> Option<Looping> {
        match speaker(output, cx) {
            Ok(webrtc) => loop_on(&webrtc, sound),
            Err(reason) => {
                log::warn!("the {sound:?} cannot be played: {reason}");
                None
            }
        }
    }

    /// Plays `sound` over and over through `webrtc`, a call's own, until it is stopped; `None`
    /// when it could not start.
    pub(crate) fn loop_on(webrtc: &Arc<WebRtc>, sound: Sound) -> Option<Looping> {
        match samples(sound) {
            Ok(samples) => webrtc
                .play(super::number(sound), samples, true)
                .map(|playing| Looping {
                    webrtc: webrtc.clone(),
                    playing,
                }),
            Err(reason) => {
                log::warn!("the {sound:?} cannot be played: {reason}");
                None
            }
        }
    }
}

/// The web's speaker: Web Audio.
#[cfg(target_family = "wasm")]
mod speaker {
    pub(crate) use super::web_speaker::{Looping, play, start_loop};
}

/// The phones' builds, which play no sound yet.
#[cfg(not(calls))]
mod speaker {
    use super::Sound;
    use aspen_client_core::preferences::DeviceChoice;
    use gpui_kit::App;

    pub fn play(sound: Sound, _: &DeviceChoice, _: &mut App) {
        log::info!("this build plays no sounds, so not the {sound:?}");
    }
}

#[cfg(target_family = "wasm")]
mod web_speaker;

/// The number a speaker knows `sound` by, which no other sound shares: its place in
/// `Sound::ALL`.
#[cfg(native_media)]
pub(crate) fn number(sound: Sound) -> u32 {
    let place = Sound::ALL
        .iter()
        .position(|each| *each == sound)
        .unwrap_or(Sound::ALL.len());
    u32::try_from(place).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_is_the_file_its_sound_names() {
        let folder = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/app/src/features/notifications/sounds/"
        );
        for sound in Sound::ALL {
            let file = std::fs::read(format!("{folder}{}", sound.file()))
                .unwrap_or_else(|error| panic!("{}: {error}", sound.file()));
            assert!(
                file == recording(sound),
                "{sound:?} is not {}",
                sound.file()
            );
        }
    }

    #[test]
    fn every_sound_has_a_recording_it_can_play() {
        for sound in Sound::ALL {
            let samples = samples(sound).expect("the recording decodes");
            assert!(!samples.is_empty(), "{sound:?}'s recording is empty");
        }
    }
}
