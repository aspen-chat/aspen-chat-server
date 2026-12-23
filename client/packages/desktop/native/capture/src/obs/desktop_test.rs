//! Captures from the Windows desktop the tests run on, through the bundled libobs, judging the
//! picture libobs makes for the encoder by its brightness. Ignored: each needs a desktop, a
//! Notepad it opens, and `ASPEN_TEST_LIBOBS` naming the bundled libobs (`native/libobs`), whose
//! `bin/64bit` must be on the `PATH` for the test program to start at all.

use super::capture::{follow_display, tone_map};
use super::hook::window_layer;
use super::startup::{ensure_started, reset_video};
use super::{capture_kinds, cstring, ffi};
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
/// `window_capture`'s method that goes through Windows.Graphics.Capture.
const WGC: i64 = 2;
/// Black in the partial range the output uses: a picture brighter than this has something in it.
const BLACK_LUMA: f64 = 16.0;

static LUMA_SUM: AtomicU64 = AtomicU64::new(0);
static LUMA_SAMPLES: AtomicU64 = AtomicU64::new(0);

/// Adds the brightness of a grid of the frame's pixels, from its NV12 brightness plane.
unsafe extern "C" fn measure(_: *mut c_void, frame: *mut ffi::video_data) {
    let frame = unsafe { &*frame };
    let (plane, stride) = (frame.data[0], frame.linesize[0] as usize);
    if plane.is_null() {
        return;
    }
    let mut sum = 0u64;
    let mut samples = 0u64;
    for y in (0..HEIGHT as usize).step_by(16) {
        for x in (0..WIDTH as usize).step_by(16) {
            sum += u64::from(unsafe { *plane.add(y * stride + x) });
            samples += 1;
        }
    }
    LUMA_SUM.fetch_add(sum, Ordering::Relaxed);
    LUMA_SAMPLES.fetch_add(samples, Ordering::Relaxed);
}

/// The picture's average brightness over the next `wait`.
fn brightness_over(wait: Duration) -> f64 {
    LUMA_SUM.store(0, Ordering::Relaxed);
    LUMA_SAMPLES.store(0, Ordering::Relaxed);
    std::thread::sleep(wait);
    let samples = LUMA_SAMPLES.load(Ordering::Relaxed);
    assert!(samples > 0, "libobs made no frames");
    LUMA_SUM.load(Ordering::Relaxed) as f64 / samples as f64
}

/// Notepad's window, as `kind`'s targets name it, with libobs started and Notepad open.
fn notepad(kind: &str) -> (std::process::Child, String) {
    open("notepad.exe", "Notepad.exe", kind)
}

/// `program`'s window, whose executable is `executable`, as `kind`'s targets name it, with
/// libobs started and the program open.
fn open(program: &str, executable: &str, kind: &str) -> (std::process::Child, String) {
    let libobs = std::env::var("ASPEN_TEST_LIBOBS").expect("ASPEN_TEST_LIBOBS");
    let plugin_dir = format!("{libobs}/obs-plugins/64bit");
    let data_dir = format!("{libobs}/data");
    ensure_started(&plugin_dir, &data_dir).expect("libobs starts");
    // Notepad holds none of the test's output, which a pipe reading it would wait on.
    let opened = std::process::Command::new(program)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap_or_else(|_| panic!("{program} starts"));
    std::thread::sleep(Duration::from_secs(2));
    let kinds = capture_kinds(Some(&plugin_dir), Some(&data_dir), false).expect("a listing");
    let target = kinds
        .iter()
        .find(|listed| listed.kind == kind)
        .and_then(|listed| {
            listed
                .targets
                .iter()
                .find(|target| target.value.ends_with(&format!(":{executable}")))
        })
        .unwrap_or_else(|| panic!("{executable}'s window among {kind}'s targets"))
        .value
        .clone();
    eprintln!("capturing {target}");
    (opened, target)
}

fn bounds() -> ffi::vec2 {
    let mut bounds = ffi::vec2::default();
    bounds.__bindgen_anon_1.__bindgen_anon_1.x = WIDTH as f32;
    bounds.__bindgen_anon_1.__bindgen_anon_1.y = HEIGHT as f32;
    bounds
}

/// A source of `kind` made from `json`, as a share makes it, with the display followed and,
/// when `tone_mapped`, an HDR picture tone-mapped as a share's is.
unsafe fn source_of(kind: &str, json: &str, name: &str, tone_mapped: bool) -> *mut ffi::obs_source {
    unsafe {
        let json_c = cstring(json).unwrap();
        let settings = ffi::obs_data_create_from_json(json_c.as_ptr());
        let hdr = follow_display(kind, Some(json), settings);
        let kind_c = cstring(kind).unwrap();
        let name_c = cstring(name).unwrap();
        let source =
            ffi::obs_source_create(kind_c.as_ptr(), name_c.as_ptr(), settings, ptr::null_mut());
        ffi::obs_data_release(settings);
        assert!(!source.is_null(), "libobs has {kind}");
        if let Some(hdr) = hdr.filter(|_| tone_mapped) {
            let input = if kind == "game_capture" {
                hdr.peak_nits
            } else {
                hdr.sdr_white_nits
            };
            tone_map(
                source,
                &format!("{name}-tone-map"),
                input,
                hdr.sdr_white_nits,
            );
        }
        source
    }
}

unsafe fn add_fitted(
    scene: *mut ffi::obs_scene,
    source: *mut ffi::obs_source,
) -> *mut ffi::obs_scene_item {
    unsafe {
        let item = ffi::obs_scene_add(scene, source);
        ffi::obs_sceneitem_set_bounds_type(item, ffi::OBS_BOUNDS_SCALE_INNER);
        ffi::obs_sceneitem_set_bounds_alignment(item, 0);
        ffi::obs_sceneitem_set_bounds(item, &bounds());
        item
    }
}

/// The brightness of the scene's picture over three seconds, the scene then torn down as
/// `capture::release` tears a share's down.
unsafe fn measure_scene(
    scene: *mut ffi::obs_scene,
    items: &[*mut ffi::obs_scene_item],
    sources: &[*mut ffi::obs_source],
) -> f64 {
    unsafe {
        ffi::obs_set_output_source(0, ffi::obs_scene_get_source(scene));
        ffi::obs_add_raw_video_callback(ptr::null(), Some(measure), ptr::null_mut());
        let brightness = brightness_over(Duration::from_secs(3));
        for &source in sources {
            eprintln!(
                "white level {} nits: brightness {brightness:.1}, source {}x{}",
                ffi::obs_get_video_sdr_white_level(),
                ffi::obs_source_get_width(source),
                ffi::obs_source_get_height(source),
            );
        }
        ffi::obs_remove_raw_video_callback(Some(measure), ptr::null_mut());
        ffi::obs_set_output_source(0, ptr::null_mut());
        for &item in items {
            ffi::obs_sceneitem_remove(item);
        }
        ffi::obs_scene_release(scene);
        for &source in sources {
            ffi::obs_source_release(source);
        }
        ffi::obs_wait_for_destroy_queue();
        brightness
    }
}

/// Every check in one test, on one thread: libobs's window capture breaks once sources were
/// made from a thread that has since exited, and each test runs on a thread of its own. The
/// helper makes every capture from its one request thread.
#[test]
#[ignore = "needs a Windows desktop and ASPEN_TEST_LIBOBS: see the module's comment"]
fn captures_of_a_notepad_window_show_it() {
    let (mut notepad, window_target) = notepad("window_capture");
    let game_target = window_target.clone();
    let (window, game) = unsafe {
        reset_video(WIDTH, HEIGHT, 30).expect("video");
        let json = serde_json::json!({ "window": window_target, "method": WGC }).to_string();
        let source = source_of("window_capture", &json, "aspen-test-window", true);
        let scene = ffi::obs_scene_create(c"aspen-test-scene".as_ptr());
        let item = add_fitted(scene, source);
        let window = measure_scene(scene, &[item], &[source]);

        // A game capture of a window that is not a game: its hook delivers nothing, and the
        // window capture beneath it shows.
        reset_video(WIDTH, HEIGHT, 30).expect("video");
        let json =
            serde_json::json!({ "window": game_target, "capture_mode": "window" }).to_string();
        let scene = ffi::obs_scene_create(c"aspen-test-game-scene".as_ptr());
        let game = source_of("game_capture", &json, "aspen-test-game", true);
        let (beneath, beneath_item) = window_layer(u64::MAX, Some(&json), scene, &bounds(), None)
            .expect("the window beneath");
        let game_item = add_fitted(scene, game);
        let layered = measure_scene(scene, &[beneath_item, game_item], &[beneath, game]);
        (window, layered)
    };
    let _ = notepad.kill();
    let _ = notepad.wait();

    // Paint's white canvas, captured with the tone mapping a share has and without: on an HDR
    // display libobs's own mapping dulls white, and the share's brings it back.
    let (mut paint, paint_target) = open("mspaint.exe", "mspaint.exe", "window_capture");
    let json = serde_json::json!({ "window": paint_target, "method": WGC }).to_string();
    let measure_paint = |tone_mapped: bool, name: &str| unsafe {
        reset_video(WIDTH, HEIGHT, 30).expect("video");
        let source = source_of("window_capture", &json, name, tone_mapped);
        let scene = ffi::obs_scene_create(cstring(&format!("{name}-scene")).unwrap().as_ptr());
        let item = add_fitted(scene, source);
        measure_scene(scene, &[item], &[source])
    };
    let mapped = measure_paint(true, "aspen-test-paint-mapped");
    let unmapped = measure_paint(false, "aspen-test-paint-unmapped");
    let hdr = super::process_watch::window_named(&json)
        .and_then(super::display::display_of)
        .expect("Paint's display")
        .hdr;
    let _ = paint.kill();
    let _ = paint.wait();
    eprintln!("Paint: {mapped:.1} tone-mapped, {unmapped:.1} by libobs alone");

    assert!(
        window > BLACK_LUMA + 4.0,
        "the window capture came out black ({window:.1})"
    );
    assert!(
        game > BLACK_LUMA + 4.0,
        "the game capture came out black ({game:.1})"
    );
    if hdr {
        assert!(
            mapped > unmapped + 4.0,
            "tone mapping left white dulled ({mapped:.1} against {unmapped:.1})"
        );
    }
}
