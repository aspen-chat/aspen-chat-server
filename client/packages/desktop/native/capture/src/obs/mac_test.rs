//! The macOS encoders as the app ships them: libobs started from the OBS release files
//! `scripts/fetch-libobs.mjs` fetched for this architecture, encoding libobs's own empty picture,
//! which needs no Screen Recording permission. Ignored: each needs those files fetched.

use super::Sink;
use super::capture::start_output;
use super::startup::ensure_started;
use super::{ffi, h264};
use std::ptr;
use std::time::Duration;

/// H.264's `profile_idc` for the baseline profile.
const BASELINE: u8 = 66;
/// `constraint_set1_flag`, which makes a baseline stream constrained baseline.
const CONSTRAINT_SET1: u8 = 0x40;

/// The fetched modules of the architecture the test runs on.
fn plugin_dir() -> String {
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    format!(
        "{}/../libobs-mac/{arch}/PlugIns",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// The `profile_idc` and constraint flags of the first SPS in Annex B `data`.
fn sps_profile(data: &[u8]) -> Option<(u8, u8)> {
    (0..data.len()).find_map(|at| match data[at..] {
        [0, 0, 1, header, profile, constraints, ..] if header & 0x1f == 7 => {
            Some((profile, constraints))
        }
        _ => None,
    })
}

#[test]
#[ignore = "needs `pnpm fetch:libobs` on a Mac"]
fn videotoolbox_is_sent_as_constrained_baseline() {
    ensure_started(&plugin_dir(), "").expect("libobs starts");
    let (output, encoder, chosen) = unsafe {
        start_output(1, 2_500, ptr::null_mut(), || Sink {
            video: None,
            parameter_sets: None,
            audio: None,
        })
    }
    .expect("an encoder starts");
    let id = chosen.id.to_string_lossy().into_owned();
    std::thread::sleep(Duration::from_secs(1));
    let mut extra: *mut u8 = ptr::null_mut();
    let mut size = 0usize;
    let sets = unsafe {
        assert!(
            ffi::obs_encoder_get_extra_data(encoder, &mut extra, &mut size),
            "{id} gave no parameter sets"
        );
        std::slice::from_raw_parts(extra, size).to_vec()
    };
    let mut sent = sets.clone();
    h264::constrain_baseline(&mut sent);
    unsafe {
        ffi::obs_output_stop(output);
        ffi::obs_output_release(output);
        ffi::obs_encoder_release(encoder);
    }
    assert!(
        id.starts_with("com.apple.videotoolbox."),
        "{id} was chosen over VideoToolbox"
    );
    let (profile, constraints) = sps_profile(&sent).expect("an SPS among the parameter sets");
    assert_eq!(profile, BASELINE, "{id} encodes profile {profile}");
    assert_ne!(
        constraints & CONSTRAINT_SET1,
        0,
        "{id}'s baseline is sent without the constrained flag (constraints {constraints:#04x}; \
         encoded as {:?})",
        sps_profile(&sets)
    );
}

#[test]
fn the_profile_is_read_from_the_first_sps() {
    let pps_then_sps = [0, 0, 0, 1, 0x68, 0xce, 0, 0, 1, 0x67, 66, 0xc0, 31];
    assert_eq!(sps_profile(&pps_then_sps), Some((66, 0xc0)));
    assert_eq!(sps_profile(&[0, 0, 1, 0x68, 0xce]), None);
}
