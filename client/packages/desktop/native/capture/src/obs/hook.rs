//! The window beneath a game capture. A game capture's hook may deliver nothing: the game may
//! not have presented yet, an anti-cheat may refuse the hook (after which the source never
//! tries again), the window may not be a game at all, or a hook that ran may stop. So each game
//! capture is laid over a window capture of the same window through Windows.Graphics.Capture,
//! which shows from the first frame, and is hidden while the hook delivers frames
//! (`watch_hook`). The sound is the share's own either way.

use super::{SESSION, cstring, ffi};
use crate::Result;
use std::ptr;
use std::time::Duration;

const HOOK_POLL: Duration = Duration::from_millis(250);
/// `game_capture`'s `hook_rate` that retries a hook every 0.4 s rather than every 4 s.
pub(super) const HOOK_RATE_FASTEST: i64 = 3;
/// `window_capture`'s capture method that goes through Windows.Graphics.Capture.
const WINDOW_CAPTURE_WGC: i64 = 2;

/// A window capture, through Windows.Graphics.Capture, of the window the game capture's
/// `settings` (as JSON) name, added to `scene` with `bounds`, beneath whatever is added after it.
/// On an HDR display, `sdr_white_nits` is its SDR white, to which the window is tone-mapped.
pub(super) unsafe fn window_layer(
    serial: u64,
    settings: Option<&str>,
    scene: *mut ffi::obs_scene,
    bounds: &ffi::vec2,
    sdr_white_nits: Option<f32>,
) -> Result<(*mut ffi::obs_source, *mut ffi::obs_scene_item)> {
    unsafe {
        let data = match settings {
            Some(json) => {
                let json_c = cstring(json)?;
                let data = ffi::obs_data_create_from_json(json_c.as_ptr());
                if data.is_null() {
                    return Err("settings are not a JSON object".into());
                }
                data
            }
            None => ffi::obs_data_create(),
        };
        ffi::obs_data_set_int(data, c"method".as_ptr(), WINDOW_CAPTURE_WGC);
        let name = cstring(&format!("aspen-window-{serial}"))?;
        let source = ffi::obs_source_create(
            c"window_capture".as_ptr(),
            name.as_ptr(),
            data,
            ptr::null_mut(),
        );
        ffi::obs_data_release(data);
        if source.is_null() {
            return Err("libobs has no source of kind window_capture".into());
        }
        #[cfg(target_os = "windows")]
        if let Some(white) = sdr_white_nits {
            super::capture::tone_map(
                source,
                &format!("aspen-window-tone-map-{serial}"),
                white,
                white,
            );
        }
        #[cfg(not(target_os = "windows"))]
        let _ = sdr_white_nits;
        let item = ffi::obs_scene_add(scene, source);
        ffi::obs_sceneitem_set_bounds_type(item, ffi::OBS_BOUNDS_SCALE_INNER);
        ffi::obs_sceneitem_set_bounds_alignment(item, 0);
        ffi::obs_sceneitem_set_bounds(item, bounds);
        Ok((source, item))
    }
}

/// Watches capture `serial`'s game hook from a thread of its own for as long as the capture
/// runs: the window beneath is hidden while the game capture has a size (its hook is delivering
/// frames) and shown whenever it has none, each change logged.
pub(super) fn watch_hook(serial: u64) {
    let _ = std::thread::Builder::new()
        .name("aspen-hook-watch".into())
        .spawn(move || {
            let mut hooked = false;
            loop {
                std::thread::sleep(HOOK_POLL);
                let session = SESSION.lock().expect("session lock");
                let Some(current) = session.as_ref().filter(|s| s.serial == serial) else {
                    return;
                };
                if current.window_item.is_null() {
                    return;
                }
                let now_hooked = unsafe { ffi::obs_source_get_width(current.source) } > 0;
                if now_hooked == hooked {
                    continue;
                }
                hooked = now_hooked;
                unsafe { ffi::obs_sceneitem_set_visible(current.window_item, !hooked) };
                drop(session);
                if hooked {
                    eprintln!(
                        "aspen-capture: the game capture hook is delivering frames; the window \
                         capture beneath is hidden"
                    );
                } else {
                    eprintln!(
                        "aspen-capture: the game capture hook stopped delivering frames; showing \
                         the window through Windows.Graphics.Capture"
                    );
                }
            }
        });
}
