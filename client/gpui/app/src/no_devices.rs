//! Running on none of the machine's sound devices or cameras, for a program that drives the app:
//! nothing it drives is heard from the machine's speakers, and its microphone and cameras are
//! never opened. Calls, the notification sounds, rings, and the media players take a tone for a
//! microphone and measure what they would play rather than play it (`CallAudio`), a call's camera
//! is the pattern (`CallCamera`), and the browser helper is muted (`ASPEN_BROWSER_MUTED`). The
//! headless drivers turn it on (`support::drive::app`), and so does the desktop app when started
//! with [`VARIABLE`] set, for a driver of the app on a real platform. A shared screen is left as
//! it is: the drivers that check the system's picker need it.

use gpui_kit::{App, Global};

/// The environment variable that starts the desktop app on none of the machine's devices, when set
/// to anything.
pub const VARIABLE: &str = "ASPEN_NO_DEVICES";

struct NoDevices;

impl Global for NoDevices {}

/// Turns it on, before anything plays or a call starts. A driver that measures what is played sets
/// its own `CallAudio` afterwards.
pub fn install(cx: &mut App) {
    cx.set_global(NoDevices);
    #[cfg(calls)]
    {
        use crate::calls::live::{CallAudio, CallCamera};
        use aspen_client_webrtc::{Audio, CameraChoice};
        use std::sync::Arc;
        cx.set_global(CallAudio(Audio::Tone {
            hz: 440.,
            played: Arc::new(|_| {}),
            cues: Arc::new(|_| {}),
        }));
        cx.set_global(CallCamera(CameraChoice::Pattern));
    }
}

pub fn installed(cx: &App) -> bool {
    cx.has_global::<NoDevices>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn it_takes_the_tone_and_the_pattern(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert!(!installed(cx));
            install(cx);
            assert!(installed(cx));
            #[cfg(calls)]
            {
                use crate::calls::live::{CallAudio, CallCamera};
                use aspen_client_webrtc::{Audio, CameraChoice};
                assert!(matches!(cx.global::<CallAudio>().0, Audio::Tone { .. }));
                assert!(matches!(cx.global::<CallCamera>().0, CameraChoice::Pattern));
            }
        });
    }
}
