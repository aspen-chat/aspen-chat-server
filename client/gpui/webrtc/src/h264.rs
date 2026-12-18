//! H.264 in Linux's calls: what the shim's OpenH264 factories (`shim/linux.cc`) call, over the
//! library the factory's [`H264Library`] holds (`aspen_client_media::openh264::call`). Each
//! function is given the context `awr_factory_create` was, or a decoder or an encoder one of them
//! made, and the shim uses each decoder and encoder from one thread at a time.

use crate::H264Library;
use aspen_client_media::openh264::call::{CallDecoder, CallEncoder, EncoderSettings, Planes};
use std::ffi::c_void;

/// `AwrPlanes` (`shim/shim.h`).
#[repr(C)]
pub struct AwrPlanes {
    width: i32,
    height: i32,
    y: *const u8,
    y_stride: i32,
    u: *const u8,
    u_stride: i32,
    v: *const u8,
    v_stride: i32,
}

/// `AwrEncoded` (`shim/shim.h`).
#[repr(C)]
pub struct AwrEncoded {
    data: *const u8,
    len: usize,
    keyframe: i32,
}

/// The library `h264` holds now; `None` for a null context.
fn found(h264: *mut c_void) -> Option<aspen_client_media::openh264::Found> {
    // SAFETY: the factory keeps its `H264Library` until it is destroyed, after every connection
    // and so every codec made of it.
    unsafe { h264.cast::<H264Library>().as_ref() }?.get()
}

#[unsafe(no_mangle)]
extern "C" fn awr_h264_available(h264: *mut c_void) -> i32 {
    i32::from(found(h264).is_some())
}

#[unsafe(no_mangle)]
extern "C" fn awr_h264_decoder_open(h264: *mut c_void) -> *mut c_void {
    let Some(found) = found(h264) else {
        return std::ptr::null_mut();
    };
    match CallDecoder::open(&found) {
        Ok(decoder) => Box::into_raw(Box::new(decoder)).cast(),
        Err(why) => {
            log::warn!("no H.264 decoder for a call: {why}");
            std::ptr::null_mut()
        }
    }
}

/// `decoder` is a `CallDecoder`; `out`'s planes are its own until its next call.
#[unsafe(no_mangle)]
extern "C" fn awr_h264_decode(
    decoder: *mut c_void,
    data: *const u8,
    len: usize,
    out: *mut AwrPlanes,
) -> i32 {
    // SAFETY: made by `awr_h264_decoder_open` and not yet closed, used from one thread at a time.
    let decoder = unsafe { &mut *decoder.cast::<CallDecoder>() };
    // SAFETY: the shim's access unit, `len` bytes, alive through this call.
    let access_unit = unsafe { std::slice::from_raw_parts(data, len) };
    match decoder.decode(access_unit) {
        Ok(Some(picture)) => {
            let planes = picture.planes();
            let (Ok(width), Ok(height), Ok(y_stride), Ok(u_stride), Ok(v_stride)) = (
                i32::try_from(planes.width),
                i32::try_from(planes.height),
                i32::try_from(planes.y_stride),
                i32::try_from(planes.u_stride),
                i32::try_from(planes.v_stride),
            ) else {
                return -1;
            };
            // SAFETY: the shim's out parameter.
            unsafe {
                *out = AwrPlanes {
                    width,
                    height,
                    y: planes.y.as_ptr(),
                    y_stride,
                    u: planes.u.as_ptr(),
                    u_stride,
                    v: planes.v.as_ptr(),
                    v_stride,
                };
            }
            1
        }
        Ok(None) => 0,
        Err(why) => {
            log::debug!("{why}");
            -1
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn awr_h264_decoder_close(decoder: *mut c_void) {
    // SAFETY: made by `awr_h264_decoder_open`, closed once.
    drop(unsafe { Box::from_raw(decoder.cast::<CallDecoder>()) });
}

#[unsafe(no_mangle)]
extern "C" fn awr_h264_encoder_open(
    h264: *mut c_void,
    max_bps: u32,
    start_bps: u32,
    max_fps: f64,
    screen: i32,
) -> *mut c_void {
    let Some(found) = found(h264) else {
        return std::ptr::null_mut();
    };
    let settings = EncoderSettings {
        max_bps,
        start_bps,
        max_fps: max_fps as f32,
        screen: screen != 0,
    };
    match CallEncoder::open(&found, settings) {
        Ok(encoder) => Box::into_raw(Box::new(encoder)).cast(),
        Err(why) => {
            log::warn!("no H.264 encoder for a call: {why}");
            std::ptr::null_mut()
        }
    }
}

/// `encoder` is a `CallEncoder`; `out`'s bytes are its own until its next call.
#[unsafe(no_mangle)]
extern "C" fn awr_h264_encode(
    encoder: *mut c_void,
    frame: *const AwrPlanes,
    keyframe: i32,
    out: *mut AwrEncoded,
) -> i32 {
    // SAFETY: made by `awr_h264_encoder_open` and not yet closed, used from one thread at a time.
    let encoder = unsafe { &mut *encoder.cast::<CallEncoder>() };
    // SAFETY: the shim's frame, alive through this call.
    let frame = unsafe { &*frame };
    let (Ok(width), Ok(height), Ok(y_stride), Ok(u_stride), Ok(v_stride)) = (
        usize::try_from(frame.width),
        usize::try_from(frame.height),
        usize::try_from(frame.y_stride),
        usize::try_from(frame.u_stride),
        usize::try_from(frame.v_stride),
    ) else {
        return -1;
    };
    let chroma_rows = height.div_ceil(2);
    // SAFETY: an I420 buffer's planes, each its stride by its rows, alive through this call.
    let plane = |data: *const u8, len: usize| unsafe { std::slice::from_raw_parts(data, len) };
    let planes = Planes {
        width,
        height,
        y: plane(frame.y, y_stride * height),
        u: plane(frame.u, u_stride * chroma_rows),
        v: plane(frame.v, v_stride * chroma_rows),
        y_stride,
        u_stride,
        v_stride,
    };
    match encoder.encode(&planes, keyframe != 0) {
        Ok(Some(encoded)) => {
            // SAFETY: the shim's out parameter.
            unsafe {
                *out = AwrEncoded {
                    data: encoded.access_unit.as_ptr(),
                    len: encoded.access_unit.len(),
                    keyframe: i32::from(encoded.keyframe),
                };
            }
            1
        }
        Ok(None) => 0,
        Err(why) => {
            log::warn!("{why}");
            -1
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn awr_h264_encoder_rates(encoder: *mut c_void, bps: u32, fps: f64) {
    // SAFETY: as `awr_h264_encode`.
    let encoder = unsafe { &mut *encoder.cast::<CallEncoder>() };
    encoder.set_rates(bps, fps as f32);
}

#[unsafe(no_mangle)]
extern "C" fn awr_h264_encoder_close(encoder: *mut c_void) {
    // SAFETY: made by `awr_h264_encoder_open`, closed once.
    drop(unsafe { Box::from_raw(encoder.cast::<CallEncoder>()) });
}
