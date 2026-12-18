//! A media player through what the library gives it: its VP8, VP9, and AV1 decoders, whose
//! pictures must be shown when the sound beside them is heard, and a factory's speakers, which
//! must play the player's sound and keep its clock.

#![cfg(webrtc_linked)]

use aspen_client_media::player::Status;
use aspen_client_media::testing::{fixture_player, is_white, opened, sync_offsets, wait_for};
use aspen_client_media::video::NoVideo;
use aspen_client_webrtc::{
    Audio, H264Library, LibraryDecoders, PlayedLevel, Speaker, VideoCodecs, WebRtc,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The speakers' timing in these checks, as `loopback.rs` has it.
const SPEAKER: Speaker = Speaker {
    wake: Duration::from_millis(150),
    keep_awake: Duration::from_secs(1),
    start_limit: Duration::from_secs(2),
    end_grace: Duration::from_secs(1),
};

#[test]
fn each_codecs_pictures_are_shown_when_the_sound_beside_them_is_heard() {
    for name in ["sync-vp8.webm", "sync-vp9.webm", "sync-av1.webm"] {
        // A speaker holding 60 ms, as a Bluetooth headset might.
        let offsets = sync_offsets(
            name,
            Arc::new(LibraryDecoders),
            Duration::from_millis(60),
            is_white,
        );
        eprintln!("{name}: each flash's picture is {offsets:.3?} s from its beep");
        for offset in offsets {
            // A frame is 33 ms; the check looks for a new picture each millisecond, and its threads
            // wake a little late.
            assert!(
                offset.abs() < 0.010,
                "{name}: a picture is {offset:.3} s from its sound"
            );
        }
    }
}

#[test]
fn a_sound_plays_through_a_factorys_speakers_to_its_end() {
    let levels = Arc::new(Mutex::new(Vec::new()));
    let kept = levels.clone();
    let cues: PlayedLevel = Arc::new(move |rms| kept.lock().unwrap().push(rms));
    let webrtc = WebRtc::new(
        Audio::Tone {
            hz: 440.0,
            played: Arc::new(|_| {}),
            cues,
        },
        SPEAKER,
        VideoCodecs::All(H264Library::default()),
    )
    .unwrap();
    let player = fixture_player("tone.opus", Some(webrtc.media_speaker()), Arc::new(NoVideo));
    assert_eq!(opened(&player).status, Status::Paused);
    let started = Instant::now();
    player.play();
    let state = wait_for(&player, Duration::from_secs(6), |status| {
        matches!(status, Status::Ended)
    });
    let took = started.elapsed().as_secs_f64();
    assert_eq!(state.status, Status::Ended);
    // Two seconds of sound, after the device's wake.
    assert!((1.95..2.8).contains(&took), "it played for {took:.3} s");
    // The tone is at an eighth of full scale: its root mean square is about 0.088.
    let loud = levels
        .lock()
        .unwrap()
        .iter()
        .filter(|&&rms| rms > 0.05)
        .count();
    assert!((15..=22).contains(&loud), "{loud} tenths were heard loud");
}
