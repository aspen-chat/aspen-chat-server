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
    /// The source in the scene, by its kind (`game_capture`, `window_capture`), and its size: a
    /// game capture whose hook delivers no frame has none.
    source_kind: String,
    /// The colour space the source draws in, as it would answer the scene: an HDR picture is
    /// in one of the two extended spaces, and libobs tone-maps it for the SDR output.
    color_space: &'static str,
    /// Whether the window capture beneath a game capture is shown, when there is one.
    window_shown: Option<bool>,
    source_size: (u32, u32),
    video: SendCounts,
    /// The sound's sender, when the capture carries sound.
    audio: Option<SendCounts>,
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
        let (source_kind, source_size) = unsafe {
            let kind = ffi::obs_source_get_id(current.source);
            (
                if kind.is_null() {
                    "unknown".to_string()
                } else {
                    std::ffi::CStr::from_ptr(kind)
                        .to_string_lossy()
                        .into_owned()
                },
                (
                    ffi::obs_source_get_width(current.source),
                    ffi::obs_source_get_height(current.source),
                ),
            )
        };
        let color_space = unsafe { color_space_of(current.source) };
        let window_shown = (!current.window_item.is_null())
            .then(|| unsafe { ffi::obs_sceneitem_visible(current.window_item) });
        let (active_fps, drawn, lagged) = unsafe {
            (
                ffi::obs_get_active_fps(),
                ffi::obs_get_total_frames(),
                ffi::obs_get_lagged_frames(),
            )
        };
        drop(session);
        let sink = SINK.lock().expect("sink lock");
        let video = sink
            .as_ref()
            .and_then(|sink| sink.video.as_ref().map(|video| video.counts()))
            .unwrap_or_default();
        let audio = sink
            .as_ref()
            .and_then(|sink| sink.audio.as_ref().map(|audio| audio.counts()));
        drop(sink);
        Some(Self {
            at: Instant::now(),
            active_fps,
            drawn,
            lagged,
            encoded,
            dropped,
            source_kind,
            color_space,
            window_shown,
            source_size,
            video,
            audio,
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
            "aspen-capture: {} ({}) at {}x{}{}; libobs {:.1} fps ({:.1} drawn/s, {} lagged); encoder \
             {:.1} frames/s ({} dropped); str0m took {:.1} frames/s at {:.0} kbps, refused {}, \
             unplaced {}; estimate {} kbps; {} keyframes asked for",
            self.source_kind,
            self.color_space,
            self.source_size.0,
            self.source_size.1,
            match self.window_shown {
                Some(true) => ", the window beneath shown",
                Some(false) => ", the window beneath hidden",
                None => "",
            },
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
        let path = &video.path;
        let rtt = path.rtt.map_or_else(
            || "unknown".to_string(),
            |rtt| format!("{} ms", rtt.as_millis()),
        );
        let loss = path.loss.map_or_else(
            || "unknown".to_string(),
            |loss| format!("{:.1}%", loss * 100.0),
        );
        // A receiver holds the picture back until its sound has caught up with it, so sound
        // stamped well behind the picture shows as a picture that late.
        let sound_behind = match (self.audio.and_then(|a| a.last_pts_us), video.last_pts_us) {
            (Some(sound), Some(picture)) => format!("{:.0} ms", (picture - sound) / 1000.0),
            (None, _) if self.audio.is_none() => "no sound".to_string(),
            _ => "unknown".to_string(),
        };
        eprintln!(
            "aspen-capture: path: {:.0} kbps on the wire, {} datagrams the socket would not send, \
             round trip {rtt}, loss {loss}, {} NACKs for the picture; sound stamped \
             {sound_behind} behind the picture",
            rate(path.sent_bytes, then.path.sent_bytes) * 8.0 / 1000.0,
            video.failed_sends.saturating_sub(then.failed_sends),
            path.video_nacks.saturating_sub(then.path.video_nacks),
        );
    }
}

/// The colour space `source` draws in when every space is acceptable, by name.
unsafe fn color_space_of(source: *mut ffi::obs_source) -> &'static str {
    if source.is_null() {
        return "none";
    }
    let spaces = [
        ffi::GS_CS_SRGB,
        ffi::GS_CS_SRGB_16F,
        ffi::GS_CS_709_EXTENDED,
        ffi::GS_CS_709_SCRGB,
    ];
    // A source reads its texture's format to answer, which needs the graphics context.
    let space = unsafe {
        ffi::obs_enter_graphics();
        let space = ffi::obs_source_get_color_space(source, spaces.len(), spaces.as_ptr());
        ffi::obs_leave_graphics();
        space
    };
    match space {
        ffi::GS_CS_SRGB => "sRGB",
        ffi::GS_CS_SRGB_16F => "sRGB, 16-bit float",
        ffi::GS_CS_709_EXTENDED => "Rec. 709 extended, HDR",
        ffi::GS_CS_709_SCRGB => "scRGB, HDR",
        _unknown => "unknown",
    }
}
