//! Shares through the desktop portal, asked on a D-Bus session bus of this test's own: first with
//! no portal to serve it, then with one of the test's own (`support/fake_portal.rs`) whose picker
//! the user closes, that says the share failed, and that crashes while its picker is open. The
//! capturer hears each only while the share's thread drives GLib's main context, and the share
//! must say what became of it. The bus starts nothing when asked for (`support/private_bus.rs`).
//! One test in a process of its own, since the bus is named to GIO by the environment. Linux's
//! alone: on macOS the same choice opens the system's picker on the machine's own screen, which no
//! check may do.

#![cfg(all(webrtc_linked, target_os = "linux"))]

#[allow(
    dead_code,
    reason = "the app's driver has a screen picked, which needs a PipeWire this test does without"
)]
#[path = "support/fake_portal.rs"]
mod fake_portal;
#[path = "support/private_bus.rs"]
mod private_bus;

use aspen_client_webrtc::{
    Audio, H264Library, ScreenChoice, ScreenContent, ShareState, Speaker, VideoCodecs, WebRtc,
};
use fake_portal::{Answer, FakePortal};
use private_bus::Bus;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use voice_client::peer_connection::TrackId;

/// A share under way, and what it told.
struct Share<'a> {
    webrtc: &'a WebRtc,
    track: TrackId,
    told: Receiver<ShareState>,
}

impl<'a> Share<'a> {
    fn open(webrtc: &'a WebRtc) -> Self {
        let (tell, told) = channel();
        let tell = Mutex::new(tell);
        let track = webrtc
            .open_screen(
                ScreenChoice::System,
                ScreenContent::Detail,
                Box::new(move |state| {
                    let _ = tell.lock().unwrap().send(state);
                }),
            )
            .expect("a screen track");
        Self {
            webrtc,
            track,
            told,
        }
    }

    /// Nothing is told while the picker is open.
    fn waits(&self) {
        let told = self.told.recv_timeout(Duration::from_millis(500));
        assert_eq!(told, Err(RecvTimeoutError::Timeout));
    }

    /// The share tells `state`, and nothing after it.
    fn ends_as(self, state: ShareState) {
        let told = self.told.recv_timeout(Duration::from_secs(15));
        assert_eq!(told, Ok(state), "what the share told within 15 s");
        self.webrtc.close_track(&self.track);
        assert_eq!(self.told.try_iter().collect::<Vec<_>>(), []);
    }
}

#[test]
fn a_share_says_what_its_portal_made_of_it() {
    // SAFETY: before WebRTC or GIO start any thread, in this test's own process.
    let bus = unsafe { Bus::start_as_session() };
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

    Share::open(&webrtc).ends_as(ShareState::Ended);

    let portal = FakePortal::start(&bus.address);
    for (answer, state) in [
        (Answer::Cancelled, ShareState::Declined),
        (Answer::Failed, ShareState::Ended),
    ] {
        let share = Share::open(&webrtc);
        portal.wait_for_picker();
        share.waits();
        portal.answer(answer);
        share.ends_as(state);
        portal.wait_for_no_session();
    }

    let share = Share::open(&webrtc);
    portal.wait_for_picker();
    share.waits();
    assert!(portal.in_session());
    portal.crash();
    share.ends_as(ShareState::Ended);
}
