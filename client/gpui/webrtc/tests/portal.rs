//! A share through the desktop portal, asked on a D-Bus session bus of this test's own, which no
//! portal serves: the portal's capturer must hear the failure, which it does only while the share's
//! thread drives GLib's main context, and the share must say it ended. The bus starts nothing
//! when asked for (`support/private_bus.rs`). A process of its own, since the bus is named to GIO
//! by the environment. Linux's alone: on macOS the same choice opens the system's picker on the
//! machine's own screen, which no check may do.

#![cfg(all(webrtc_linked, target_os = "linux"))]

#[path = "support/private_bus.rs"]
mod private_bus;

use aspen_client_webrtc::{
    Audio, H264Library, ScreenChoice, ScreenContent, ShareState, Speaker, VideoCodecs, WebRtc,
};
use private_bus::Bus;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[test]
fn a_share_with_no_portal_to_answer_it_ends() {
    // SAFETY: before WebRTC or GIO start any thread, in this test's own process.
    let _bus = unsafe { Bus::start_as_session() };
    let webrtc = WebRtc::new(
        Audio::Tone {
            hz: 0.0,
            played: Arc::new(|_| {}),
            cues: Arc::new(|_| {}),
        },
        Speaker {
            wake: Duration::from_millis(150),
            keep_awake: Duration::from_secs(10),
            start_limit: Duration::from_secs(2),
            end_grace: Duration::from_secs(1),
        },
        VideoCodecs::All(H264Library::default()),
    )
    .expect("WebRTC starts");
    let told = Arc::new(Mutex::new(Vec::new()));
    let kept = told.clone();
    let screen = webrtc
        .open_screen(
            ScreenChoice::System,
            ScreenContent::Detail,
            Box::new(move |state| kept.lock().unwrap().push(state)),
        )
        .expect("a screen track");
    let started = Instant::now();
    while told.lock().unwrap().is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "the share told nothing within 15 s"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(*told.lock().unwrap(), vec![ShareState::Ended]);
    webrtc.close_track(&screen);
}
