//! The captures: the kinds this platform has, starting a capture of a picture with its sound or
//! of sound alone, and stopping it, releasing its libobs objects, and shutting libobs down.

#[cfg(not(target_os = "linux"))]
use super::OUTPUT_AUDIO_ID;
use super::hook::{HOOK_RATE_FASTEST, watch_hook, window_layer};
use super::report::report_rates;
use super::startup::{ensure_started, reset_video};
use super::{
    EncoderFeedback, MIN_BITRATE_KBPS, OUTPUT_AV_ID, OUTPUT_ID, SESSION, SESSIONS_STARTED, SINK,
    STARTUP, Session, Sink, cstring, ffi,
};
#[cfg(not(target_os = "linux"))]
use crate::AudioStart;
use crate::rtp::{RtpSender, StreamKind};
use crate::{AudioOptions, CaptureKind, CaptureTarget, Result, StartOptions};
use std::borrow::Cow;
use std::ffi::{CStr, c_char};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn plugin_dir(options: Option<&String>) -> String {
    options
        .cloned()
        .unwrap_or_else(|| env!("OBS_DEFAULT_PLUGIN_DIR").to_string())
}

fn data_dir(options: Option<&String>) -> String {
    options
        .cloned()
        .unwrap_or_else(|| env!("OBS_DEFAULT_DATA_DIR").to_string())
}

/// One capture kind this platform can use for a game: the video source, the setting that
/// names its window, and where the same application's sound comes from.
struct KindEntry {
    kind: &'static str,
    property: &'static str,
    audio: KindAudio,
}

/// Where a capture kind's sound comes from. Each platform's kinds use one of the two.
enum KindAudio {
    /// The video source makes it itself, so the audio kind is listed empty: macOS's
    /// `screen_capture` takes the application's sound from the same ScreenCaptureKit stream as
    /// its picture.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Own,
    /// A source of its own, whose `property` takes the video source's window value.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    Source {
        kind: &'static str,
        property: &'static str,
    },
}

/// The kinds, best first. Windows captures a process's audio by the same window string
/// (`wasapi_process_output_capture`, OBS's "Application Audio Capture", a beta feature). macOS
/// captures an application (`screen_capture` type 2, by bundle id), every window it has on one
/// display, with its sound. Linux has none: its window and screen capture goes through the
/// desktop portal, which only the process owning the requesting window can raise, so the shell
/// shares the picture through the browser's own screen share and this helper supplies only the
/// sound, through its own PipeWire capture.
#[cfg(target_os = "windows")]
const KINDS: &[KindEntry] = &[
    KindEntry {
        kind: "game_capture",
        property: "window",
        audio: KindAudio::Source {
            kind: "wasapi_process_output_capture",
            property: "window",
        },
    },
    KindEntry {
        kind: "window_capture",
        property: "window",
        audio: KindAudio::Source {
            kind: "wasapi_process_output_capture",
            property: "window",
        },
    },
];
#[cfg(target_os = "macos")]
const KINDS: &[KindEntry] = &[KindEntry {
    kind: "screen_capture",
    property: "application",
    audio: KindAudio::Own,
}];
#[cfg(target_os = "linux")]
const KINDS: &[KindEntry] = &[];

/// Whether a loaded module registered `id`, among the kinds `enumerate` lists
/// (`obs_enum_source_types`, `obs_enum_encoder_types`). Asking libobs for an id nobody
/// registered is no error: it makes a placeholder that fails when first used, so what may be
/// missing is checked here first.
unsafe fn registered(
    id: &CStr,
    enumerate: unsafe extern "C" fn(usize, *mut *const c_char) -> bool,
) -> bool {
    let mut index = 0;
    let mut found: *const c_char = ptr::null();
    while unsafe { enumerate(index, &mut found) } {
        if !found.is_null() && unsafe { CStr::from_ptr(found) } == id {
            return true;
        }
        index += 1;
    }
    false
}

/// The game capture kinds this platform has, with the windows each can be pointed at.
pub fn capture_kinds(
    plugin_dir_override: Option<&String>,
    data_dir_override: Option<&String>,
    quiet: bool,
) -> Result<Vec<CaptureKind>> {
    ensure_started(
        &plugin_dir(plugin_dir_override),
        &data_dir(data_dir_override),
    )?;
    let mut kinds = Vec::new();
    for entry in KINDS {
        let id = cstring(entry.kind)?;
        if !unsafe { registered(&id, ffi::obs_enum_source_types) } {
            continue;
        }
        let audio = match entry.audio {
            KindAudio::Own => Some(crate::AudioKind {
                kind: String::new(),
                property: String::new(),
                targets: None,
            }),
            KindAudio::Source { kind, property } => {
                let audio_id = cstring(kind)?;
                unsafe { registered(&audio_id, ffi::obs_enum_source_types) }.then(|| {
                    crate::AudioKind {
                        kind: kind.to_string(),
                        property: property.to_string(),
                        targets: None,
                    }
                })
            }
        };
        let (targets, unavailable) = unsafe { targets_of(&id, entry.property, quiet)? };
        kinds.push(CaptureKind {
            kind: entry.kind.to_string(),
            property: entry.property.to_string(),
            targets,
            audio,
            unavailable,
        });
    }
    Ok(kinds)
}

/// What a kind can be pointed at, or why nothing can be listed. On macOS, the applications
/// ScreenCaptureKit lists with a window (`super::mac`), which are what `screen_capture`'s own
/// application list holds, less those with nothing to share. ScreenCaptureKit lists nothing
/// without the Screen Recording permission, and asking it raises the system's prompt for it, so
/// a `quiet` listing asks it only once the permission is given; without it, or when
/// ScreenCaptureKit will not list, the kind is listed with no applications and the reason, and
/// the rest of the listing (the test clip) stands.
#[cfg(target_os = "macos")]
unsafe fn targets_of(
    _: &CStr,
    _: &str,
    quiet: bool,
) -> Result<(Vec<CaptureTarget>, Option<String>)> {
    if quiet && !super::mac::may_record_screen() {
        return Ok((Vec::new(), Some(super::mac::needs_permission())));
    }
    Ok(match super::mac::applications() {
        Ok(applications) => (applications, None),
        Err(reason) => (Vec::new(), Some(reason)),
    })
}

/// What a kind can be pointed at: the items of its window list, which asks no permission.
#[cfg(not(target_os = "macos"))]
unsafe fn targets_of(
    id: &CStr,
    property: &str,
    _quiet: bool,
) -> Result<(Vec<CaptureTarget>, Option<String>)> {
    Ok((unsafe { window_targets(id, property)? }, None))
}

/// Asks a throwaway source of `id` for the items of its window list property.
#[cfg(not(target_os = "macos"))]
unsafe fn window_targets(id: &CStr, property: &str) -> Result<Vec<CaptureTarget>> {
    let property_c = cstring(property)?;
    let source = unsafe {
        ffi::obs_source_create_private(id.as_ptr(), c"aspen-probe".as_ptr(), ptr::null_mut())
    };
    if source.is_null() {
        return Ok(Vec::new());
    }
    let mut targets = Vec::new();
    unsafe {
        let properties = ffi::obs_source_properties(source);
        if !properties.is_null() {
            let list = ffi::obs_properties_get(properties, property_c.as_ptr());
            if !list.is_null() {
                let count = ffi::obs_property_list_item_count(list);
                for index in 0..count {
                    let name = ffi::obs_property_list_item_name(list, index);
                    let value = ffi::obs_property_list_item_string(list, index);
                    if name.is_null() || value.is_null() {
                        continue;
                    }
                    let value = CStr::from_ptr(value).to_string_lossy().into_owned();
                    if value.is_empty() {
                        continue;
                    }
                    targets.push(CaptureTarget {
                        name: CStr::from_ptr(name).to_string_lossy().into_owned(),
                        value,
                    });
                }
            }
            ffi::obs_properties_destroy(properties);
        }
        ffi::obs_source_release(source);
    }
    Ok(targets)
}

/// One H.264 encoder the picture may go through: a libobs encoder id, what it alone needs set
/// beside the settings every encoder gets (`encoder_settings`), and how a new bitrate is set.
pub(super) struct VideoEncoder {
    pub(super) id: &'static CStr,
    configure: unsafe fn(*mut ffi::obs_data),
    pub(super) set_bitrate: unsafe fn(*mut ffi::obs_data, i64),
}

/// The encoders, best first. The GPU's spares the game its cores, so the GPU encoders come
/// before `obs_x264`, which every build has.
///
/// On Windows each GPU module registers its encoder only when the test program it runs at load
/// (`obs-nvenc-test`, `obs-qsv-test`, `obs-amf-test`, found beside this executable) finds that
/// vendor's GPU, so with one GPU the order decides nothing; with two, the first vendor present
/// wins, and when the picture is rendered on another adapter the module reroutes to its own
/// non-texture encoder, which reads each frame back through the CPU.
///
/// On macOS `mac-videotoolbox` registers an encoder for each H.264 encoder VideoToolbox lists,
/// under VideoToolbox's own ids: Apple silicon's media engine, and the Intel GPU of an Intel Mac
/// that has one. VideoToolbox's software encoder is left to x264, whose output is the same on
/// every platform.
///
/// `ASPEN_CAPTURE_ENCODER` names one of these ids to use alone, for finding out whether a GPU's
/// encoder is what is going wrong.
const VIDEO_ENCODERS: &[VideoEncoder] = &[
    VideoEncoder {
        id: c"obs_nvenc_h264_tex",
        configure: configure_nvenc,
        set_bitrate: set_plain_bitrate,
    },
    VideoEncoder {
        id: c"obs_qsv11_v2",
        configure: configure_qsv,
        set_bitrate: set_plain_bitrate,
    },
    VideoEncoder {
        id: c"h264_texture_amf",
        configure: configure_amf,
        set_bitrate: set_plain_bitrate,
    },
    VideoEncoder {
        id: c"com.apple.videotoolbox.videoencoder.ave.avc",
        configure: configure_videotoolbox,
        set_bitrate: set_videotoolbox_bitrate,
    },
    VideoEncoder {
        id: c"com.apple.videotoolbox.videoencoder.h264.gva",
        configure: configure_videotoolbox,
        set_bitrate: set_videotoolbox_bitrate,
    },
    VideoEncoder {
        id: c"obs_x264",
        configure: configure_x264,
        set_bitrate: set_plain_bitrate,
    },
];

unsafe fn set_plain_bitrate(settings: *mut ffi::obs_data, kbps: i64) {
    unsafe { ffi::obs_data_set_int(settings, c"bitrate".as_ptr(), kbps) };
}

/// What every encoder is told: a constant bitrate, the baseline profile (the constrained one as
/// each names it: x264 and NVENC set the constraint flag on `baseline`, AMF has a name for it,
/// and VideoToolbox's is marked constrained by the output, `h264::constrain_baseline`), which
/// every browser decodes, Firefox's OpenH264 included, no B-frames, so none can be lost
/// (`bf`, which QSV reads over its own `bframes`; x264 has none under the zero-latency tune), and
/// a keyframe every second, which is how long a new viewer waits, since libobs cannot be asked
/// for one. The output puts the parameter sets in front of every keyframe that does not carry
/// its own (`startup`): only VideoToolbox's do.
unsafe fn encoder_settings(encoder: &VideoEncoder, bitrate_kbps: i64) -> *mut ffi::obs_data {
    unsafe {
        let settings = ffi::obs_data_create();
        ffi::obs_data_set_string(settings, c"rate_control".as_ptr(), c"CBR".as_ptr());
        ffi::obs_data_set_string(settings, c"profile".as_ptr(), c"baseline".as_ptr());
        ffi::obs_data_set_int(settings, c"bf".as_ptr(), 0);
        ffi::obs_data_set_int(settings, c"keyint_sec".as_ptr(), 1);
        (encoder.configure)(settings);
        (encoder.set_bitrate)(settings, bitrate_kbps);
        settings
    }
}

/// NVIDIA: the middle preset with the low-latency tuning, one pass, and no lookahead, so a frame
/// leaves the encoder as soon as it is encoded.
unsafe fn configure_nvenc(settings: *mut ffi::obs_data) {
    unsafe {
        ffi::obs_data_set_string(settings, c"preset".as_ptr(), c"p4".as_ptr());
        ffi::obs_data_set_string(settings, c"tune".as_ptr(), c"ll".as_ptr());
        ffi::obs_data_set_string(settings, c"multipass".as_ptr(), c"disabled".as_ptr());
        ffi::obs_data_set_bool(settings, c"lookahead".as_ptr(), false);
    }
}

/// Intel: the balanced target usage with one frame in flight.
unsafe fn configure_qsv(settings: *mut ffi::obs_data) {
    unsafe {
        ffi::obs_data_set_string(settings, c"target_usage".as_ptr(), c"TU4".as_ptr());
        ffi::obs_data_set_string(settings, c"latency".as_ptr(), c"ultra-low".as_ptr());
    }
}

/// AMD: the quality preset, which the module lowers to what the GPU keeps up with at this size
/// and rate, and the profile named outright.
unsafe fn configure_amf(settings: *mut ffi::obs_data) {
    unsafe {
        ffi::obs_data_set_string(settings, c"preset".as_ptr(), c"quality".as_ptr());
        ffi::obs_data_set_string(
            settings,
            c"profile".as_ptr(),
            c"constrained_baseline".as_ptr(),
        );
    }
}

/// VideoToolbox: no frame reordering (its own `bframes`, which it reads over `bf`). Its constant
/// bitrate needs Apple silicon; on an Intel Mac the module takes an average bitrate instead, so
/// that one is capped at the bitrate over each second (`set_videotoolbox_bitrate`), which Apple
/// silicon's constant bitrate leaves unread.
unsafe fn configure_videotoolbox(settings: *mut ffi::obs_data) {
    unsafe {
        ffi::obs_data_set_bool(settings, c"bframes".as_ptr(), false);
        ffi::obs_data_set_bool(settings, c"limit_bitrate".as_ptr(), true);
        ffi::obs_data_set_double(settings, c"max_bitrate_window".as_ptr(), 1.0);
    }
}

/// VideoToolbox's bitrate, with the cap an Intel Mac's average bitrate is held under.
unsafe fn set_videotoolbox_bitrate(settings: *mut ffi::obs_data, kbps: i64) {
    unsafe {
        ffi::obs_data_set_int(settings, c"bitrate".as_ptr(), kbps);
        ffi::obs_data_set_int(settings, c"max_bitrate".as_ptr(), kbps);
    }
}

/// x264: the preset a game leaves the cores for, tuned for zero latency.
unsafe fn configure_x264(settings: *mut ffi::obs_data) {
    unsafe {
        ffi::obs_data_set_string(settings, c"preset".as_ptr(), c"veryfast".as_ptr());
        ffi::obs_data_set_string(settings, c"tune".as_ptr(), c"zerolatency".as_ptr());
    }
}

/// The encoders to try, in order: those of `VIDEO_ENCODERS` a loaded module registered, or the
/// one `ASPEN_CAPTURE_ENCODER` names.
unsafe fn video_encoders() -> Result<Vec<&'static VideoEncoder>> {
    let is_registered =
        |encoder: &&VideoEncoder| unsafe { registered(encoder.id, ffi::obs_enum_encoder_types) };
    let Some(forced) = std::env::var_os("ASPEN_CAPTURE_ENCODER") else {
        return Ok(VIDEO_ENCODERS.iter().filter(is_registered).collect());
    };
    let forced = forced.to_string_lossy();
    let Some(encoder) = VIDEO_ENCODERS
        .iter()
        .find(|encoder| encoder.id.to_bytes() == forced.as_bytes())
    else {
        let known: Vec<_> = VIDEO_ENCODERS
            .iter()
            .map(|encoder| encoder.id.to_string_lossy())
            .collect();
        return Err(format!(
            "ASPEN_CAPTURE_ENCODER names {forced}, which is none of {}",
            known.join(", ")
        ));
    };
    if !is_registered(&encoder) {
        return Err(format!(
            "ASPEN_CAPTURE_ENCODER names {forced}, which no loaded module registered (its test program found no GPU of that vendor, or is not beside this executable)"
        ));
    }
    Ok(vec![encoder])
}

/// Makes the picture's encoder and the output and starts them, trying each encoder in turn
/// until one starts. A module registers its encoder on finding the GPU, but libobs makes the
/// encoder itself only as the output starts, and that is where a driver without the codec, or
/// a GPU already encoding all it can, turns it down. Returns the output, the encoder, and which
/// one it is; on failure nothing made here is left behind, and the sink is cleared.
pub(super) unsafe fn start_output(
    serial: u64,
    bitrate_kbps: i64,
    audio_encoder: *mut ffi::obs_encoder,
    sink: impl Fn() -> Sink,
) -> Result<(
    *mut ffi::obs_output,
    *mut ffi::obs_encoder,
    &'static VideoEncoder,
)> {
    let encoders = unsafe { video_encoders()? };
    if encoders.is_empty() {
        return Err("libobs has no H.264 encoder".into());
    }
    let output_name = cstring(&format!("aspen-output-{serial}"))?;
    let mut failures = Vec::new();
    for candidate in encoders {
        let id = candidate.id.to_str().expect("encoder ids are ASCII");
        let encoder_name = cstring(&format!("aspen-{id}-{serial}"))?;
        unsafe {
            let settings = encoder_settings(candidate, bitrate_kbps);
            let encoder = ffi::obs_video_encoder_create(
                candidate.id.as_ptr(),
                encoder_name.as_ptr(),
                settings,
                ptr::null_mut(),
            );
            ffi::obs_data_release(settings);
            if encoder.is_null() {
                failures.push(format!("{id} could not be created"));
                continue;
            }
            ffi::obs_encoder_set_video(encoder, ffi::obs_get_video());
            let output = ffi::obs_output_create(
                if audio_encoder.is_null() {
                    OUTPUT_ID.as_ptr()
                } else {
                    OUTPUT_AV_ID.as_ptr()
                },
                output_name.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if output.is_null() {
                ffi::obs_encoder_release(encoder);
                return Err("the packet output could not be created".into());
            }
            // An encoded output takes its media from its encoders.
            ffi::obs_output_set_video_encoder(output, encoder);
            if !audio_encoder.is_null() {
                ffi::obs_output_set_audio_encoder(output, audio_encoder, 0);
            }
            *SINK.lock().expect("sink lock") = Some(sink());
            if ffi::obs_output_start(output) {
                return Ok((output, encoder, candidate));
            }
            let reason = ffi::obs_output_get_last_error(output);
            let reason = if reason.is_null() {
                "did not start".to_string()
            } else {
                CStr::from_ptr(reason).to_string_lossy().into_owned()
            };
            eprintln!("aspen-capture: {id}: {reason}");
            failures.push(format!("{id}: {reason}"));
            *SINK.lock().expect("sink lock") = None;
            ffi::obs_output_release(output);
            ffi::obs_encoder_release(encoder);
        }
    }
    Err(format!(
        "no H.264 encoder started ({})",
        failures.join("; ")
    ))
}

/// The log's account of a capture as it starts: what it shows, by which method, at what size,
/// and where its sound comes from. The encoder is told once it has started.
fn start_line(options: &StartOptions, width: u32, height: u32, fps: u32, kbps: u32) -> String {
    let method: Cow<str> = match options.kind.as_str() {
        "game_capture" => "a game capture through OBS's hook, over a window capture through \
                           Windows.Graphics.Capture that shows until the hook delivers frames"
            .into(),
        "window_capture" => "a window capture through Windows.Graphics.Capture".into(),
        "screen_capture" => "a ScreenCaptureKit capture".into(),
        other => format!("a {other} source").into(),
    };
    let shown = KINDS
        .iter()
        .find(|entry| entry.kind == options.kind)
        .and_then(|entry| {
            let settings = options.settings.as_deref()?;
            let settings: serde_json::Value = serde_json::from_str(settings).ok()?;
            settings.get(entry.property).map(ToString::to_string)
        })
        .unwrap_or_else(|| "what its settings name".into());
    let sound = match &options.audio {
        None => "no sound".to_string(),
        Some(audio) if audio.kind.is_empty() => "the sound its own source captures".to_string(),
        Some(audio) => format!("sound from {}", audio.kind),
    };
    format!(
        "capturing {shown} by {method}, {width}x{height} at {fps} fps, at most {kbps} kb/s, \
         with {sound}"
    )
}

/// Starts capturing: the source, sized into the output, encoded, and sent on the capture
/// connection (`rtp`). Answers with the id of the encoder the picture goes through. One capture at a time;
/// a second call while one runs is an error.
pub fn start_capture(options: StartOptions) -> Result<&'static str> {
    ensure_started(
        &plugin_dir(options.plugin_dir.as_ref()),
        &data_dir(options.data_dir.as_ref()),
    )?;
    let mut session = SESSION.lock().expect("session lock");
    if session.is_some() {
        return Err("a capture is already running".into());
    }
    let width = options.width.unwrap_or(1920).clamp(16, 7680);
    let height = options.height.unwrap_or(1080).clamp(16, 4320);
    let fps = options.fps.unwrap_or(60).clamp(1, 240);
    let bitrate_kbps = options
        .bitrate_kbps
        .unwrap_or(6000)
        .clamp(MIN_BITRATE_KBPS, 100_000);
    let sender = RtpSender::start(
        StreamKind::Video,
        Arc::new(EncoderFeedback),
        MIN_BITRATE_KBPS,
        bitrate_kbps,
    )?;
    // The encoder starts where the sender's steering does, below what the path is thought to
    // carry, and rises from there with the estimate to at most the bitrate asked for.
    let bitrate = i64::from(sender.starting_kbps().unwrap_or(bitrate_kbps));
    let audio_sender = match &options.audio {
        Some(_) => Some(RtpSender::start(
            StreamKind::Audio,
            Arc::new(EncoderFeedback),
            MIN_BITRATE_KBPS,
            bitrate_kbps,
        )?),
        None => None,
    };

    unsafe {
        reset_video(width, height, fps)?;

        let kind = cstring(&options.kind)?;
        let settings = match &options.settings {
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
        // Names are unique per capture: libobs destroys a released source a little later, on
        // its graphics thread, and renames a newcomer that collides with one still going.
        let serial = SESSIONS_STARTED.fetch_add(1, Ordering::SeqCst);
        let source_name = cstring(&format!("aspen-capture-{serial}"))?;
        let scene_name = cstring(&format!("aspen-scene-{serial}"))?;
        if options.kind == "game_capture"
            && !ffi::obs_data_has_user_value(settings, c"hook_rate".as_ptr())
        {
            ffi::obs_data_set_int(settings, c"hook_rate".as_ptr(), HOOK_RATE_FASTEST);
        }
        eprintln!(
            "aspen-capture: {}",
            start_line(&options, width, height, fps, bitrate_kbps)
        );
        #[cfg(target_os = "windows")]
        if options.kind == "game_capture" {
            super::shared_hook::log_shared_hook(options.settings.as_deref());
        }
        #[cfg(target_os = "windows")]
        let hdr = follow_display(&options.kind, options.settings.as_deref(), settings);
        #[cfg(target_os = "macos")]
        let placement = match place_application(&options.kind, settings) {
            Ok(placement) => placement,
            Err(reason) => {
                ffi::obs_data_release(settings);
                sender.stop();
                if let Some(audio) = &audio_sender {
                    audio.stop();
                }
                return Err(reason);
            }
        };
        let source = ffi::obs_source_create(
            kind.as_ptr(),
            source_name.as_ptr(),
            settings,
            ptr::null_mut(),
        );
        ffi::obs_data_release(settings);
        if source.is_null() {
            return Err(format!("libobs has no source of kind {}", options.kind));
        }
        #[cfg(target_os = "windows")]
        if let Some(hdr) = hdr {
            let input_nits = if options.kind == "game_capture" {
                hdr.peak_nits
            } else {
                hdr.sdr_white_nits
            };
            tone_map(
                source,
                &format!("aspen-tone-map-{serial}"),
                input_nits,
                hdr.sdr_white_nits,
            );
        }

        let scene = ffi::obs_scene_create(scene_name.as_ptr());
        let bounds = ffi::vec2 {
            __bindgen_anon_1: ffi::vec2__bindgen_ty_1 {
                __bindgen_anon_1: ffi::vec2__bindgen_ty_1__bindgen_ty_1 {
                    x: width as f32,
                    y: height as f32,
                },
            },
        };
        let (window_source, window_item) = if options.kind == "game_capture" {
            #[cfg(target_os = "windows")]
            let white = hdr.map(|hdr| hdr.sdr_white_nits);
            #[cfg(not(target_os = "windows"))]
            let white = None;
            match window_layer(serial, options.settings.as_deref(), scene, &bounds, white) {
                Ok(layer) => layer,
                Err(reason) => {
                    eprintln!(
                        "aspen-capture: no window capture beneath the game capture: {reason}"
                    );
                    (ptr::null_mut(), ptr::null_mut())
                }
            }
        } else {
            (ptr::null_mut(), ptr::null_mut())
        };
        let item = ffi::obs_scene_add(scene, source);
        // The picture fits inside the output, centred, keeping its shape.
        ffi::obs_sceneitem_set_bounds_type(item, ffi::OBS_BOUNDS_SCALE_INNER);
        ffi::obs_sceneitem_set_bounds_alignment(item, 0);
        ffi::obs_sceneitem_set_bounds(item, &bounds);
        ffi::obs_set_output_source(0, ffi::obs_scene_get_source(scene));

        let (audio_source, audio_encoder) = match &options.audio {
            Some(audio) => match create_audio(audio, serial) {
                Ok(created) => created,
                Err(reason) => {
                    sender.stop();
                    if let Some(audio) = &audio_sender {
                        audio.stop();
                    }
                    release(Session {
                        serial,
                        source,
                        scene,
                        item,
                        window_source,
                        window_item,
                        encoder: ptr::null_mut(),
                        video_encoder: None,
                        output: ptr::null_mut(),
                        audio_source: ptr::null_mut(),
                        audio_encoder: ptr::null_mut(),
                    });
                    return Err(reason);
                }
            },
            None => (ptr::null_mut(), ptr::null_mut()),
        };

        let sink = || Sink {
            video: Some(Arc::clone(&sender)),
            parameter_sets: None,
            audio: audio_sender.clone(),
        };
        let (output, encoder, video_encoder) =
            match start_output(serial, bitrate, audio_encoder, sink) {
                Ok(started) => started,
                Err(reason) => {
                    sender.stop();
                    if let Some(audio) = &audio_sender {
                        audio.stop();
                    }
                    release(Session {
                        serial,
                        source,
                        scene,
                        item,
                        window_source,
                        window_item,
                        encoder: ptr::null_mut(),
                        video_encoder: None,
                        output: ptr::null_mut(),
                        audio_source,
                        audio_encoder,
                    });
                    return Err(reason);
                }
            };
        let encoder_id = video_encoder.id.to_str().expect("encoder ids are ASCII");
        eprintln!("aspen-capture: encoding with {encoder_id}");
        *session = Some(Session {
            serial,
            source,
            scene,
            item,
            window_source,
            window_item,
            encoder,
            video_encoder: Some(video_encoder),
            output,
            audio_source,
            audio_encoder,
        });
        if !window_item.is_null() {
            watch_hook(serial);
        }
        #[cfg(target_os = "windows")]
        if options.kind == "game_capture" || options.kind == "window_capture" {
            super::process_watch::watch_process(serial, options.settings.clone());
        }
        #[cfg(target_os = "macos")]
        match placement {
            Some(super::mac::Placement {
                pid: Some(pid),
                name,
                ..
            }) => super::mac::end_with_process(serial, pid, name),
            Some(super::mac::Placement {
                pid: None, name, ..
            }) => eprintln!(
                "aspen-capture: {name} does not run as one process, so its capture will not end on its own"
            ),
            None => {}
        }
        report_rates(serial);
        Ok(encoder_id)
    }
}

/// Points a capture of an application (`screen_capture` type 2) at the display holding its
/// largest window, unless its settings already name one, and answers where the application is;
/// `None` for every other capture.
#[cfg(target_os = "macos")]
unsafe fn place_application(
    kind: &str,
    settings: *mut ffi::obs_data,
) -> Result<Option<super::mac::Placement>> {
    /// `ScreenCaptureApplicationStream` in mac-capture's `mac-sck-common.h`.
    const APPLICATION_STREAM: i64 = 2;
    unsafe {
        if kind != "screen_capture"
            || ffi::obs_data_get_int(settings, c"type".as_ptr()) != APPLICATION_STREAM
        {
            return Ok(None);
        }
        let bundle = ffi::obs_data_get_string(settings, c"application".as_ptr());
        let bundle = if bundle.is_null() {
            String::new()
        } else {
            CStr::from_ptr(bundle).to_string_lossy().into_owned()
        };
        if bundle.is_empty() {
            return Err("the capture names no application".into());
        }
        let placement = super::mac::place(&bundle)?;
        if !ffi::obs_data_has_user_value(settings, c"display".as_ptr())
            && !ffi::obs_data_has_user_value(settings, c"display_uuid".as_ptr())
        {
            // The legacy display id, which the source turns into the display's UUID itself.
            ffi::obs_data_set_int(settings, c"display".as_ptr(), i64::from(placement.display));
        }
        Ok(Some(placement))
    }
}

/// An HDR display's brightness, for mapping an HDR picture onto the SDR stream.
#[cfg(target_os = "windows")]
#[derive(Debug, Clone, Copy)]
pub(super) struct HdrDisplay {
    /// The brightest the display shows: what a game's picture reaches at most.
    pub peak_nits: f32,
    /// SDR white on the display, which becomes the stream's white.
    pub sdr_white_nits: f32,
}

/// Sets libobs up for the display the captured window is on (`super::display`): its SDR white
/// level, which libobs leaves at zero, blacking out any capture that arrives in scRGB (every
/// window capture on an HDR display), and, for a game capture on an HDR display, that a 10-bit
/// picture is HDR10 (`rgb10a2_space` `2100pq`), which the hook cannot tell from SDR, unless the
/// share's settings already say. A display that cannot be read takes OBS Studio's default level
/// and leaves the colour space as it is. Answers the display's brightness when it shows HDR, for
/// `tone_map`.
#[cfg(target_os = "windows")]
pub(super) unsafe fn follow_display(
    kind: &str,
    settings_json: Option<&str>,
    settings: *mut ffi::obs_data,
) -> Option<HdrDisplay> {
    use super::display::{FALLBACK_SDR_WHITE_NITS, display_of};
    use super::process_watch::window_named;
    /// libobs's own default, which only an HDR output uses, and the peak taken for a display
    /// DXGI reports none for.
    const HDR_NOMINAL_PEAK_NITS: f32 = 1000.0;
    let display = settings_json
        .ok_or_else(|| "the capture names no window".to_string())
        .and_then(window_named)
        .and_then(display_of);
    let (white, hdr) = match display {
        Ok(display) => {
            let peak_nits = match &display.peak_nits {
                Ok(nits) => *nits,
                Err(reason) => {
                    if display.hdr {
                        eprintln!(
                            "aspen-capture: {reason}; taking the display's peak at {HDR_NOMINAL_PEAK_NITS} nits"
                        );
                    }
                    HDR_NOMINAL_PEAK_NITS
                }
            };
            eprintln!(
                "aspen-capture: the window's display shows {}, its SDR white at {} nits, its peak at {peak_nits} nits",
                if display.hdr { "HDR" } else { "SDR" },
                display.sdr_white_nits
            );
            if display.hdr
                && kind == "game_capture"
                && !unsafe { ffi::obs_data_has_user_value(settings, c"rgb10a2_space".as_ptr()) }
            {
                unsafe {
                    ffi::obs_data_set_string(
                        settings,
                        c"rgb10a2_space".as_ptr(),
                        c"2100pq".as_ptr(),
                    );
                }
            }
            (
                display.sdr_white_nits,
                display.hdr.then_some(HdrDisplay {
                    peak_nits: peak_nits.max(display.sdr_white_nits),
                    sdr_white_nits: display.sdr_white_nits,
                }),
            )
        }
        Err(reason) => {
            eprintln!(
                "aspen-capture: {reason}; taking SDR white at {FALLBACK_SDR_WHITE_NITS} nits"
            );
            (FALLBACK_SDR_WHITE_NITS, None)
        }
    };
    unsafe { ffi::obs_set_video_levels(white, HDR_NOMINAL_PEAK_NITS) };
    hdr
}

/// Maps `source`'s HDR picture onto the SDR stream with OBS's tone mapping filter in its
/// BT.2408 maxRGB mode: brightness up to `input_nits` is brought within `output_nits`, which
/// becomes the stream's white, with only what lies near the top rolled off. Without it libobs
/// maps HDR to SDR by Reinhard's curve, which halves SDR white and flattens the whole picture.
/// A game's picture is mapped from the display's peak; a window's, SDR content, from SDR white
/// to itself, which leaves it as drawn. An SDR picture passes through the filter untouched.
#[cfg(target_os = "windows")]
pub(super) unsafe fn tone_map(
    source: *mut ffi::obs_source,
    name: &str,
    input_nits: f32,
    output_nits: f32,
) {
    /// `TRANSFORM_SDR_MAXRGB` in obs-filters' `hdr-tonemap-filter.c`.
    const TRANSFORM_SDR_MAXRGB: i64 = 2;
    unsafe {
        let Ok(name_c) = cstring(name) else {
            return;
        };
        let settings = ffi::obs_data_create();
        ffi::obs_data_set_int(settings, c"transform".as_ptr(), TRANSFORM_SDR_MAXRGB);
        ffi::obs_data_set_int(
            settings,
            c"sdr_input_maximum_nits".as_ptr(),
            input_nits.round() as i64,
        );
        ffi::obs_data_set_int(
            settings,
            c"sdr_output_maximum_nits".as_ptr(),
            output_nits.round() as i64,
        );
        let filter = ffi::obs_source_create_private(
            c"hdr_tonemap_filter".as_ptr(),
            name_c.as_ptr(),
            settings,
        );
        ffi::obs_data_release(settings);
        if filter.is_null() {
            eprintln!(
                "aspen-capture: libobs has no HDR tone mapping filter, so HDR comes out flat"
            );
            return;
        }
        ffi::obs_source_filter_add(source, filter);
        ffi::obs_source_release(filter);
        eprintln!(
            "aspen-capture: {name} maps HDR up to {input_nits} nits onto SDR white at {output_nits} nits"
        );
    }
}

/// The application's audio: its source on output channel 1 (a video capture's scene holds
/// channel 0), encoded as Opus by obs-ffmpeg. An empty kind means no source of its own: the mix
/// already carries what the video source produces, as a media file's sound. On failure what was
/// made here is released and the reason returned.
unsafe fn create_audio(
    audio: &AudioOptions,
    serial: u64,
) -> Result<(*mut ffi::obs_source, *mut ffi::obs_encoder)> {
    unsafe {
        let audio_source = if audio.kind.is_empty() {
            ptr::null_mut()
        } else {
            let audio_kind = cstring(&audio.kind)?;
            let audio_settings = match &audio.settings {
                Some(json) => {
                    let json_c = cstring(json)?;
                    let data = ffi::obs_data_create_from_json(json_c.as_ptr());
                    if data.is_null() {
                        return Err("audio settings are not a JSON object".into());
                    }
                    data
                }
                None => ffi::obs_data_create(),
            };
            let audio_name = cstring(&format!("aspen-audio-{serial}"))?;
            let audio_source = ffi::obs_source_create(
                audio_kind.as_ptr(),
                audio_name.as_ptr(),
                audio_settings,
                ptr::null_mut(),
            );
            ffi::obs_data_release(audio_settings);
            if audio_source.is_null() {
                return Err(format!("libobs has no audio source of kind {}", audio.kind));
            }
            ffi::obs_set_output_source(1, audio_source);
            audio_source
        };
        // 128 kbps stereo carries music and a game's transients cleanly; lower rates smear
        // cymbals and other dense high-frequency sound.
        let opus_settings = ffi::obs_data_create();
        ffi::obs_data_set_int(
            opus_settings,
            c"bitrate".as_ptr(),
            i64::from(audio.bitrate_kbps.unwrap_or(128).clamp(32, 320)),
        );
        let opus_name = cstring(&format!("aspen-opus-{serial}"))?;
        let audio_encoder = ffi::obs_audio_encoder_create(
            c"ffmpeg_opus".as_ptr(),
            opus_name.as_ptr(),
            opus_settings,
            0,
            ptr::null_mut(),
        );
        ffi::obs_data_release(opus_settings);
        if audio_encoder.is_null() {
            if !audio_source.is_null() {
                ffi::obs_set_output_source(1, ptr::null_mut());
                ffi::obs_source_release(audio_source);
            }
            return Err("the ffmpeg_opus encoder is not available".into());
        }
        ffi::obs_encoder_set_audio(audio_encoder, ffi::obs_get_audio());
        Ok((audio_source, audio_encoder))
    }
}

/// Starts capturing the application's sound alone, encoded as Opus and sent on the capture
/// connection (`rtp`). One capture at a time, with or without a picture.
#[cfg(not(target_os = "linux"))]
pub fn start_audio_capture(options: AudioStart) -> Result<()> {
    ensure_started(
        &plugin_dir(options.plugin_dir.as_ref()),
        &data_dir(options.data_dir.as_ref()),
    )?;
    let mut session = SESSION.lock().expect("session lock");
    if session.is_some() {
        return Err("a capture is already running".into());
    }
    if options.audio.kind.is_empty() {
        return Err("a capture of sound alone needs an audio source".into());
    }
    let serial = SESSIONS_STARTED.fetch_add(1, Ordering::SeqCst);
    let output_name = cstring(&format!("aspen-output-{serial}"))?;
    let sender = RtpSender::start(
        StreamKind::Audio,
        Arc::new(EncoderFeedback),
        MIN_BITRATE_KBPS,
        MIN_BITRATE_KBPS,
    )?;
    unsafe {
        let (audio_source, audio_encoder) = match create_audio(&options.audio, serial) {
            Ok(created) => created,
            Err(reason) => {
                sender.stop();
                return Err(reason);
            }
        };
        let sound_only = |output| Session {
            serial,
            source: ptr::null_mut(),
            scene: ptr::null_mut(),
            item: ptr::null_mut(),
            window_source: ptr::null_mut(),
            window_item: ptr::null_mut(),
            encoder: ptr::null_mut(),
            video_encoder: None,
            output,
            audio_source,
            audio_encoder,
        };
        let output = ffi::obs_output_create(
            OUTPUT_AUDIO_ID.as_ptr(),
            output_name.as_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
        );
        if output.is_null() {
            sender.stop();
            release(sound_only(ptr::null_mut()));
            return Err("the packet output could not be created".into());
        }
        ffi::obs_output_set_audio_encoder(output, audio_encoder, 0);
        *SINK.lock().expect("sink lock") = Some(Sink {
            video: None,
            parameter_sets: None,
            audio: Some(Arc::clone(&sender)),
        });
        if !ffi::obs_output_start(output) {
            let reason = ffi::obs_output_get_last_error(output);
            let reason = if reason.is_null() {
                "the output did not start".to_string()
            } else {
                CStr::from_ptr(reason).to_string_lossy().into_owned()
            };
            *SINK.lock().expect("sink lock") = None;
            sender.stop();
            release(sound_only(output));
            return Err(reason);
        }
        *session = Some(sound_only(output));
    }
    Ok(())
}

/// Which capture is running, if one is (`Session::serial`).
pub fn running_serial() -> Option<u64> {
    SESSION
        .lock()
        .expect("session lock")
        .as_ref()
        .map(|session| session.serial)
}

/// Stops the capture, if one runs. Safe to call at any time.
pub fn stop_capture() {
    let taken = SESSION.lock().expect("session lock").take();
    if let Some(session) = taken {
        unsafe {
            if !session.output.is_null() {
                ffi::obs_output_stop(session.output);
            }
            release(session);
        }
    }
    if let Some(sink) = SINK.lock().expect("sink lock").take() {
        if let Some(video) = &sink.video {
            video.stop();
        }
        if let Some(audio) = &sink.audio {
            audio.stop();
        }
    }
    // libobs destroys released sources on its graphics thread; waiting for that keeps a capture
    // started right after from colliding with the old one's objects. Before libobs has started
    // there is no queue to wait on, and asking crashes.
    if STARTUP.get().is_some_and(|started| started.is_ok()) {
        unsafe { ffi::obs_wait_for_destroy_queue() };
    }
}

/// Stops any capture and shuts libobs down. For the end of the process only: libobs cannot
/// be started again afterwards, and its graphics thread complains at exit if it is skipped.
pub fn shutdown() {
    stop_capture();
    if STARTUP.get().is_some_and(|started| started.is_ok()) {
        unsafe {
            ffi::obs_wait_for_destroy_queue();
            ffi::obs_shutdown();
        }
    }
}

unsafe fn release(session: Session) {
    unsafe {
        if !session.output.is_null() {
            ffi::obs_output_release(session.output);
        }
        if !session.encoder.is_null() {
            ffi::obs_encoder_release(session.encoder);
        }
        if !session.audio_encoder.is_null() {
            ffi::obs_encoder_release(session.audio_encoder);
        }
        ffi::obs_set_output_source(0, ptr::null_mut());
        ffi::obs_set_output_source(1, ptr::null_mut());
        if !session.audio_source.is_null() {
            ffi::obs_source_release(session.audio_source);
        }
        // The item's hold on the source is dropped now, on this thread. libobs destroys the
        // scene itself later, on its graphics thread, and a shutdown in between would tear the
        // source down from under the item.
        if !session.item.is_null() {
            ffi::obs_sceneitem_remove(session.item);
        }
        if !session.window_item.is_null() {
            ffi::obs_sceneitem_remove(session.window_item);
        }
        if !session.scene.is_null() {
            ffi::obs_scene_release(session.scene);
        }
        if !session.source.is_null() {
            ffi::obs_source_release(session.source);
        }
        if !session.window_source.is_null() {
            ffi::obs_source_release(session.window_source);
        }
    }
}
