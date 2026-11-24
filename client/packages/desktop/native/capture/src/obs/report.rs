//! What a running capture is doing, written to stderr every few seconds, a line per stage, so
//! a log taken while a share misbehaves says where its frames stop: libobs drawing them, the
//! encoder taking them, or str0m sending them.

use super::{SESSION, SINK, ffi};
use crate::rtp::SendCounts;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(5);

/// Reports the capture `serial` until another replaces it or it stops.
pub(super) fn report_rates(serial: u64) {
    let _ = std::thread::Builder::new()
        .name("aspen-report".into())
        .spawn(move || {
            let mut last = Taken::now(serial);
            loop {
                std::thread::sleep(INTERVAL);
                let Some(now) = Taken::now(serial) else {
                    return;
                };
                if let Some(before) = last {
                    now.write(&before);
                }
                last = Some(now);
            }
        });
}

/// The counters at one moment.
struct Taken {
    at: Instant,
    active_fps: f64,
    drawn: u32,
    lagged: u32,
    encoded: i32,
    dropped: i32,
    video: SendCounts,
}

impl Taken {
    /// The counters, while `serial` is the capture running.
    fn now(serial: u64) -> Option<Self> {
        let session = SESSION.lock().expect("session lock");
        let current = session.as_ref().filter(|s| s.serial == serial)?;
        let (encoded, dropped) = unsafe {
            (
                ffi::obs_output_get_total_frames(current.output),
                ffi::obs_output_get_frames_dropped(current.output),
            )
        };
        let (active_fps, drawn, lagged) = unsafe {
            (
                ffi::obs_get_active_fps(),
                ffi::obs_get_total_frames(),
                ffi::obs_get_lagged_frames(),
            )
        };
        drop(session);
        let video = SINK
            .lock()
            .expect("sink lock")
            .as_ref()
            .and_then(|sink| sink.video.as_ref().map(|video| video.counts()))
            .unwrap_or_default();
        Some(Self {
            at: Instant::now(),
            active_fps,
            drawn,
            lagged,
            encoded,
            dropped,
            video,
        })
    }

    fn write(&self, before: &Self) {
        let seconds = self
            .at
            .duration_since(before.at)
            .as_secs_f64()
            .max(f64::EPSILON);
        let rate = |now: u64, then: u64| now.saturating_sub(then) as f64 / seconds;
        let (video, then) = (&self.video, &before.video);
        eprintln!(
            "aspen-capture: libobs {:.1} fps ({:.1} drawn/s, {} lagged); encoder {:.1} frames/s \
             ({} dropped); str0m took {:.1} frames/s at {:.0} kbps, refused {}, unplaced {}; \
             estimate {} kbps; {} keyframes asked for",
            self.active_fps,
            rate(u64::from(self.drawn), u64::from(before.drawn)),
            self.lagged.saturating_sub(before.lagged),
            rate(
                u64::try_from(self.encoded).unwrap_or(0),
                u64::try_from(before.encoded).unwrap_or(0)
            ),
            self.dropped.saturating_sub(before.dropped),
            rate(video.sent, then.sent),
            rate(video.sent_bytes, then.sent_bytes) * 8.0 / 1000.0,
            video.refused.saturating_sub(then.refused),
            video.unplaced.saturating_sub(then.unplaced),
            video.estimate_kbps,
            video.keyframes_wanted.saturating_sub(then.keyframes_wanted),
        );
    }
}
