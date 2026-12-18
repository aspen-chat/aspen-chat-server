//! voice_client's platform traits over the shim (`shim/shim.h`, which says what crosses).

use crate::{
    Audio, CameraChoice, CameraError, Device, FrameSink, H264Library, PlayedLevel, Playing,
    ScreenChoice, ScreenContent, ShareEvents, ShareState, Shareable, SourceId, SourceKind, Speaker,
    VideoCodecs, VideoFrame,
};
use aspen_client_media::output::{Ring, Speaker as MediaSpeaker};
use aspen_client_media::player::OpenSpeaker;
use aspen_client_media::video::codecs::{CODEC_ID_AV1, CODEC_ID_VP8, CODEC_ID_VP9};
use aspen_client_media::video::{
    Color, Image, Matrix, Planes, VideoCodecParameters, VideoDecoder, VideoDecoders, is_key,
};
use async_trait::async_trait;
use futures::channel::oneshot;
use std::collections::HashMap;
use std::ffi::c_void;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use voice_client::peer_connection::{
    Configuration, ConnectionState, DataChannel, DataChannelObserver, DataChannelState,
    DescriptionKind, Direction, IceCandidate, IceServer, MediaKind, PeerConnection,
    PeerConnectionError, PeerConnectionFactory, PeerConnectionKind, PeerConnectionObserver,
    SendEncoding, SenderParameters, SessionDescription, SignalingState, StatsOf, TrackId,
    TransceiverId,
};

mod ffi {
    use std::ffi::c_void;

    #[repr(C)]
    pub struct AwrFactory {
        _opaque: [u8; 0],
    }
    #[repr(C)]
    pub struct AwrPc {
        _opaque: [u8; 0],
    }
    #[repr(C)]
    pub struct AwrDc {
        _opaque: [u8; 0],
    }
    #[repr(C)]
    pub struct AwrTrack {
        _opaque: [u8; 0],
    }
    #[repr(C)]
    pub struct AwrDecoder {
        _opaque: [u8; 0],
    }
    pub const AWR_CODEC_VP8: i32 = 0;
    pub const AWR_CODEC_VP9: i32 = 1;
    pub const AWR_CODEC_AV1: i32 = 2;
    #[repr(C)]
    pub struct AwrSink {
        _opaque: [u8; 0],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct AwrStr {
        pub ptr: *const u8,
        pub len: usize,
    }

    impl AwrStr {
        pub fn of(text: &str) -> Self {
            Self {
                ptr: text.as_ptr(),
                len: text.len(),
            }
        }

        /// # Safety
        /// `ptr` and `len` name readable bytes for the borrow's life.
        pub unsafe fn read(&self) -> String {
            if self.len == 0 {
                return String::new();
            }
            // SAFETY: the caller's.
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(self.ptr, self.len) })
                .into_owned()
        }
    }

    #[repr(C)]
    pub struct AwrIceServer {
        pub urls: *const AwrStr,
        pub url_count: usize,
        pub username: AwrStr,
        pub credential: AwrStr,
    }

    #[repr(C)]
    pub struct AwrEncoding {
        pub rid: AwrStr,
        pub active: i32,
        pub max_bitrate: i64,
        pub max_framerate: f64,
        pub scale_resolution_down_by: f64,
        pub network_priority: i32,
        pub bitrate_priority: f64,
    }

    #[repr(C)]
    pub struct AwrSpeaker {
        pub wake_ms: i64,
        pub keep_awake_ms: i64,
        pub start_limit_ms: i64,
        pub end_grace_ms: i64,
    }

    pub const AWR_AUDIO_SYSTEM: i32 = 0;
    pub const AWR_AUDIO_TONE: i32 = 1;
    pub const AWR_AUDIO_ROOM: i32 = 2;
    pub const AWR_VIDEO_ALL: i32 = 0;
    pub const AWR_VIDEO_H264_ALONE: i32 = 1;

    pub const AWR_SCREEN_SYSTEM: i32 = 0;
    pub const AWR_SCREEN_PATTERN: i32 = 1;
    pub const AWR_SCREEN_DISPLAY: i32 = 2;
    pub const AWR_SCREEN_WINDOW: i32 = 3;

    #[repr(C)]
    pub struct AwrPicture {
        pub pixels: *const u8,
        pub width: i32,
        pub height: i32,
    }

    impl AwrPicture {
        /// # Safety
        /// `pixels` names `width * height * 4` readable bytes for the borrow's life.
        pub unsafe fn read(&self) -> Option<crate::Picture> {
            let width = u32::try_from(self.width).ok()?;
            let height = u32::try_from(self.height).ok()?;
            let len = usize::try_from(width)
                .ok()?
                .checked_mul(usize::try_from(height).ok()?)?
                .checked_mul(4)?;
            if self.pixels.is_null() || len == 0 {
                return None;
            }
            // SAFETY: the caller's.
            let bgra = unsafe { std::slice::from_raw_parts(self.pixels, len) }.to_vec();
            Some(crate::Picture {
                width,
                height,
                bgra,
            })
        }
    }

    unsafe extern "C" {
        pub fn awr_factory_create(
            audio: i32,
            tone_hz: f64,
            played: *mut c_void,
            cues_played: *mut c_void,
            speaker: AwrSpeaker,
            h264: *mut c_void,
            video: i32,
        ) -> *mut AwrFactory;
        pub fn awr_factory_destroy(factory: *mut AwrFactory);
        pub fn awr_factory_microphone(factory: *mut AwrFactory, id: AwrStr) -> *mut AwrTrack;
        pub fn awr_factory_devices(
            factory: *mut AwrFactory,
            recording: i32,
            out: *mut c_void,
        ) -> i32;
        pub fn awr_factory_use_device(factory: *mut AwrFactory, recording: i32, index: i32) -> i32;
        pub fn awr_factory_recording(factory: *mut AwrFactory) -> i32;
        pub fn awr_factory_play(
            factory: *mut AwrFactory,
            sound: i32,
            samples: *const i16,
            count: usize,
            looped: i32,
        ) -> u64;
        pub fn awr_factory_stop_playing(factory: *mut AwrFactory, id: u64);
        pub fn awr_factory_set_input_volume(factory: *mut AwrFactory, gain: f64);

        pub fn awr_pc_create(
            factory: *mut AwrFactory,
            servers: *const AwrIceServer,
            server_count: usize,
            relay_only: i32,
            events: *mut c_void,
            error: *mut c_void,
        ) -> *mut AwrPc;
        pub fn awr_pc_destroy(pc: *mut AwrPc);
        pub fn awr_pc_create_offer(pc: *mut AwrPc, ice_restart: i32, completion: *mut c_void);
        pub fn awr_pc_create_answer(pc: *mut AwrPc, completion: *mut c_void);
        pub fn awr_pc_set_local_description(
            pc: *mut AwrPc,
            kind: i32,
            sdp: AwrStr,
            completion: *mut c_void,
        );
        pub fn awr_pc_set_remote_description(
            pc: *mut AwrPc,
            kind: i32,
            sdp: AwrStr,
            completion: *mut c_void,
        );
        pub fn awr_pc_add_ice_candidate(
            pc: *mut AwrPc,
            mid: AwrStr,
            mline_index: i32,
            candidate: AwrStr,
            completion: *mut c_void,
        );
        pub fn awr_pc_stats(pc: *mut AwrPc, of: i32, transceiver: u32, completion: *mut c_void);
        pub fn awr_pc_local_description(pc: *mut AwrPc, sdp: *mut c_void) -> i32;
        pub fn awr_pc_signaling_state(pc: *mut AwrPc) -> i32;
        pub fn awr_pc_connection_state(pc: *mut AwrPc) -> i32;
        pub fn awr_pc_add_transceiver(
            pc: *mut AwrPc,
            kind: i32,
            track: *mut AwrTrack,
            direction: i32,
            stream_id: AwrStr,
            encodings: *const AwrEncoding,
            encoding_count: usize,
            error: *mut c_void,
        ) -> i64;
        pub fn awr_pc_transceiver_mid(pc: *mut AwrPc, transceiver: u32, mid: *mut c_void) -> i32;
        pub fn awr_pc_transceiver_by_mid(pc: *mut AwrPc, mid: AwrStr) -> i64;
        pub fn awr_pc_set_direction(
            pc: *mut AwrPc,
            transceiver: u32,
            direction: i32,
            error: *mut c_void,
        ) -> i32;
        pub fn awr_pc_stop_transceiver(pc: *mut AwrPc, transceiver: u32, error: *mut c_void)
        -> i32;
        pub fn awr_pc_remove_track(pc: *mut AwrPc, transceiver: u32, error: *mut c_void) -> i32;
        pub fn awr_pc_replace_track(
            pc: *mut AwrPc,
            transceiver: u32,
            track: *mut AwrTrack,
            error: *mut c_void,
        ) -> i32;
        pub fn awr_pc_sender_parameters(
            pc: *mut AwrPc,
            transceiver: u32,
            out: *mut c_void,
            error: *mut c_void,
        ) -> i32;
        pub fn awr_pc_set_sender_parameters(
            pc: *mut AwrPc,
            transceiver: u32,
            encodings: *const AwrEncoding,
            encoding_count: usize,
            error: *mut c_void,
        ) -> i32;
        pub fn awr_pc_receiver_track(pc: *mut AwrPc, transceiver: u32) -> *mut AwrTrack;
        pub fn awr_pc_set_receiver_volume(
            pc: *mut AwrPc,
            transceiver: u32,
            volume: f64,
            error: *mut c_void,
        ) -> i32;
        pub fn awr_pc_set_configuration(
            pc: *mut AwrPc,
            servers: *const AwrIceServer,
            server_count: usize,
            relay_only: i32,
            error: *mut c_void,
        ) -> i32;
        pub fn awr_pc_create_data_channel(
            pc: *mut AwrPc,
            label: AwrStr,
            events: *mut c_void,
            error: *mut c_void,
        ) -> *mut AwrDc;

        pub fn awr_dc_observe(dc: *mut AwrDc, events: *mut c_void);
        pub fn awr_dc_send(dc: *mut AwrDc, binary: i32, data: *const u8, len: usize) -> i32;
        pub fn awr_dc_buffered_amount(dc: *mut AwrDc) -> u64;
        pub fn awr_dc_set_low_threshold(dc: *mut AwrDc, bytes: u64);
        pub fn awr_dc_state(dc: *mut AwrDc) -> i32;
        pub fn awr_dc_close(dc: *mut AwrDc);
        pub fn awr_dc_destroy(dc: *mut AwrDc);

        pub fn awr_track_id(track: *mut AwrTrack, id: *mut c_void);
        pub fn awr_track_destroy(track: *mut AwrTrack);

        pub fn awr_cameras(out: *mut c_void) -> i32;
        pub fn awr_factory_camera(
            factory: *mut AwrFactory,
            id: AwrStr,
            device: AwrStr,
            error: *mut c_void,
        ) -> *mut AwrTrack;
        pub fn awr_factory_pattern(factory: *mut AwrFactory, id: AwrStr) -> *mut AwrTrack;
        pub fn awr_screen_picker_available() -> i32;
        pub fn awr_own_picker_available() -> i32;
        #[cfg(test)]
        pub fn awr_screen_sent_size(
            width: i32,
            height: i32,
            sent_width: *mut i32,
            sent_height: *mut i32,
        );
        pub fn awr_list_sources(out: *mut c_void) -> i32;
        pub fn awr_factory_screen(
            factory: *mut AwrFactory,
            id: AwrStr,
            choice: i32,
            source: i64,
            motion: i32,
            events: *mut c_void,
        ) -> *mut AwrTrack;
        pub fn awr_track_watch(
            track: *mut AwrTrack,
            mirror: i32,
            max_width: i32,
            max_height: i32,
            context: *mut c_void,
        ) -> *mut AwrSink;
        pub fn awr_sink_destroy(sink: *mut AwrSink);

        pub fn awr_factory_add_stream(factory: *mut AwrFactory, context: *mut c_void) -> u64;
        pub fn awr_factory_stream_active(factory: *mut AwrFactory, stream: u64, active: i32)
        -> i32;
        pub fn awr_factory_remove_stream(factory: *mut AwrFactory, stream: u64);
        pub fn awr_factory_playout_delay_ms(factory: *mut AwrFactory) -> i32;

        pub fn awr_decoder_create(codec: i32) -> *mut AwrDecoder;
        pub fn awr_decoder_decode(
            decoder: *mut AwrDecoder,
            data: *const u8,
            len: usize,
            pts: i64,
            key: i32,
            context: *mut c_void,
        ) -> i32;
        pub fn awr_decoder_destroy(decoder: *mut AwrDecoder);
    }
}

use ffi::{AwrEncoding, AwrIceServer, AwrStr};

// What the shim calls back. Each is handed back the pointer Rust gave it, of the type named.

/// `out` is a `String`.
#[unsafe(no_mangle)]
extern "C" fn awr_string_set(out: *mut c_void, data: *const u8, len: usize) {
    // SAFETY: the shim passes back a `&mut String` Rust gave it, and `len` bytes at `data`.
    unsafe { *out.cast::<String>() = AwrStr { ptr: data, len }.read() };
}

/// `completion` is a `Box<Completion>`, given up here.
#[unsafe(no_mangle)]
extern "C" fn awr_complete(completion: *mut c_void, ok: i32, data: *const u8, len: usize) {
    // SAFETY: the shim answers each completion once, with the box `Completion::raw` made.
    let completion = unsafe { Box::from_raw(completion.cast::<Completion>()) };
    // SAFETY: `len` bytes at `data`.
    let text = unsafe { AwrStr { ptr: data, len }.read() };
    let _ = completion
        .0
        .send(if ok != 0 { Ok(text) } else { Err(text) });
}

/// `out` is a `Vec<Device>`.
#[unsafe(no_mangle)]
extern "C" fn awr_device(
    out: *mut c_void,
    index: i32,
    name: *const u8,
    name_len: usize,
    id: *const u8,
    id_len: usize,
) {
    // SAFETY: as `awr_string_set`.
    let (name, id) = unsafe {
        (
            AwrStr {
                ptr: name,
                len: name_len,
            }
            .read(),
            AwrStr {
                ptr: id,
                len: id_len,
            }
            .read(),
        )
    };
    if let Ok(index) = u16::try_from(index) {
        // SAFETY: the shim passes back the `&mut Vec<Device>` `devices` or `cameras` gave it.
        unsafe { &mut *out.cast::<Vec<Device>>() }.push(Device { index, name, id });
    }
}

/// `out` is a `Vec<SendEncoding>`.
#[unsafe(no_mangle)]
extern "C" fn awr_encoding(out: *mut c_void, encoding: *const AwrEncoding) {
    // SAFETY: the shim passes an encoding valid for the call.
    let encoding = unsafe { &*encoding };
    // SAFETY: as `awr_string_set`.
    let rid = unsafe { encoding.rid.read() };
    let read = SendEncoding {
        rid: (!rid.is_empty()).then_some(rid),
        active: Some(encoding.active != 0),
        max_bitrate: u32::try_from(encoding.max_bitrate).ok(),
        max_framerate: (encoding.max_framerate >= 0.0).then_some(encoding.max_framerate),
        scale_resolution_down_by: (encoding.scale_resolution_down_by >= 0.0)
            .then_some(encoding.scale_resolution_down_by),
        network_priority: priority_name(encoding.network_priority).map(str::to_string),
        priority: bitrate_priority_name(encoding.bitrate_priority).map(str::to_string),
    };
    // SAFETY: the shim passes back the `&mut Vec<SendEncoding>` `sender_parameters` gave it.
    unsafe { &mut *out.cast::<Vec<SendEncoding>>() }.push(read);
}

/// `events` is a `PcEvents`.
#[unsafe(no_mangle)]
extern "C" fn awr_pc_state(events: *mut c_void, state: i32) {
    // SAFETY: the shim calls back only while the connection lives, which its events outlive.
    let events = unsafe { &*events.cast::<PcEvents>() };
    events
        .observer
        .connection_state_changed(connection_state(state));
}

#[unsafe(no_mangle)]
extern "C" fn awr_pc_candidate(
    events: *mut c_void,
    mid: *const u8,
    mid_len: usize,
    mline_index: i32,
    candidate: *const u8,
    candidate_len: usize,
    ufrag: *const u8,
    ufrag_len: usize,
) {
    // SAFETY: as `awr_pc_state`, and the texts as `awr_string_set`.
    let (events, mid, candidate, ufrag) = unsafe {
        (
            &*events.cast::<PcEvents>(),
            AwrStr {
                ptr: mid,
                len: mid_len,
            }
            .read(),
            AwrStr {
                ptr: candidate,
                len: candidate_len,
            }
            .read(),
            AwrStr {
                ptr: ufrag,
                len: ufrag_len,
            }
            .read(),
        )
    };
    events.observer.ice_candidate(IceCandidate {
        candidate,
        sdp_mid: Some(mid),
        sdp_m_line_index: u16::try_from(mline_index).ok(),
        username_fragment: (!ufrag.is_empty()).then_some(ufrag),
    });
}

#[unsafe(no_mangle)]
extern "C" fn awr_pc_data_channel(events: *mut c_void, channel: *mut ffi::AwrDc) {
    // SAFETY: as `awr_pc_state`.
    let events = unsafe { &*events.cast::<PcEvents>() };
    let channel = Arc::new(Channel::new(channel));
    let observer = events.observer.data_channel_opened(channel.clone());
    channel.observe(observer);
}

/// `events` is a `DcEvents`.
#[unsafe(no_mangle)]
extern "C" fn awr_dc_state_changed(events: *mut c_void, state: i32) {
    // SAFETY: the shim calls back only while the channel's reader is set, which `Channel` keeps.
    let events = unsafe { &*events.cast::<DcEvents>() };
    events.observer.state_changed(channel_state(state));
}

#[unsafe(no_mangle)]
extern "C" fn awr_dc_message(events: *mut c_void, binary: i32, data: *const u8, len: usize) {
    // SAFETY: as `awr_dc_state_changed`, and `len` bytes at `data`.
    let events = unsafe { &*events.cast::<DcEvents>() };
    let bytes = if len == 0 {
        Vec::new()
    } else {
        // SAFETY: as above.
        unsafe { std::slice::from_raw_parts(data, len) }.to_vec()
    };
    if binary != 0 {
        events.observer.binary(bytes);
    } else {
        events
            .observer
            .text(String::from_utf8_lossy(&bytes).into_owned());
    }
}

#[unsafe(no_mangle)]
extern "C" fn awr_dc_low(events: *mut c_void) {
    // SAFETY: as `awr_dc_state_changed`.
    let events = unsafe { &*events.cast::<DcEvents>() };
    events.observer.buffered_amount_low();
}

#[unsafe(no_mangle)]
extern "C" fn awr_log(severity: i32, message: *const u8, len: usize) {
    // SAFETY: `len` bytes at `message`.
    let message = unsafe { AwrStr { ptr: message, len }.read() };
    let message = message.trim_end();
    // WebRTC's severities: 0 verbose, 1 info, 2 warning, 3 error.
    if severity >= 3 {
        log::error!(target: "webrtc", "{message}");
    } else if severity == 2 {
        log::warn!(target: "webrtc", "{message}");
    } else {
        log::debug!(target: "webrtc", "{message}");
    }
}

/// `played` is a `Played`.
#[unsafe(no_mangle)]
extern "C" fn awr_played(played: *mut c_void, rms: f64) {
    // SAFETY: the factory keeps its `Played` until the module that calls this is gone.
    let played = unsafe { &*played.cast::<Played>() };
    (played.0)(rms);
}

/// `context` is a `Watching`.
#[unsafe(no_mangle)]
extern "C" fn awr_frame(
    context: *mut c_void,
    bgra: *const u8,
    len: usize,
    width: i32,
    height: i32,
    timestamp_us: i64,
) {
    // SAFETY: the watch keeps its `Watching` until `awr_sink_destroy` has answered, after which
    // the shim calls this with it no more.
    let watching = unsafe { &*context.cast::<Watching>() };
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return;
    };
    // SAFETY: the shim's frame, `len` bytes, alive through this call.
    let bgra = unsafe { std::slice::from_raw_parts(bgra, len) };
    (watching.0)(VideoFrame {
        width,
        height,
        bgra,
        timestamp_us,
    });
}

/// `events` is a `Sharing`.
#[unsafe(no_mangle)]
extern "C" fn awr_share_state(events: *mut c_void, state: i32) {
    let state = match state {
        1 => ShareState::Started,
        2 => ShareState::Declined,
        // 3, and any the shim may add, ends the share.
        _ => ShareState::Ended,
    };
    // SAFETY: the shim names `events` until it calls `awr_share_done`.
    let sharing = unsafe { &*events.cast::<Sharing>() };
    (sharing.0)(state);
}

/// `out` is a `Vec<Shareable>`; a source whose thumbnail cannot be read, or of a kind this crate
/// does not know, is left out.
#[unsafe(no_mangle)]
extern "C" fn awr_source(
    out: *mut c_void,
    kind: i32,
    source: i64,
    name: *const u8,
    name_len: usize,
    thumbnail: *const ffi::AwrPicture,
    icon: *const ffi::AwrPicture,
) {
    let kind = match kind {
        ffi::AWR_SCREEN_DISPLAY => SourceKind::Screen,
        ffi::AWR_SCREEN_WINDOW => SourceKind::Window,
        _ => return,
    };
    // SAFETY: the shim passes `name_len` bytes at `name` and pictures valid for the call, `icon`
    // null where there is none.
    let (name, thumbnail, icon) = unsafe {
        (
            AwrStr {
                ptr: name,
                len: name_len,
            }
            .read(),
            thumbnail.as_ref().and_then(|picture| picture.read()),
            icon.as_ref().and_then(|picture| picture.read()),
        )
    };
    let Some(thumbnail) = thumbnail else {
        return;
    };
    // SAFETY: the shim passes back the `&mut Vec<Shareable>` `shareable_sources` gave it.
    unsafe { &mut *out.cast::<Vec<Shareable>>() }.push(Shareable {
        id: SourceId { kind, id: source },
        name,
        thumbnail,
        icon,
    });
}

/// `events` is a `Sharing`, which the shim names no more.
#[unsafe(no_mangle)]
extern "C" fn awr_share_done(events: *mut c_void) {
    // SAFETY: made by `open_screen` with `Box::into_raw`, given back once.
    drop(unsafe { Box::from_raw(events.cast::<Sharing>()) });
}

struct Sharing(ShareEvents);

/// `context` is a `Streamed`.
#[unsafe(no_mangle)]
extern "C" fn awr_stream_pull(
    context: *mut c_void,
    samples: *mut f32,
    frames: usize,
    channels: usize,
    rate: i32,
) {
    // SAFETY: the stream keeps its `Streamed` until `awr_factory_remove_stream` has answered,
    // after which the shim pulls with it no more.
    let streamed = unsafe { &*context.cast::<Streamed>() };
    // SAFETY: the shim's buffer of `frames * channels` samples, alive through this call.
    let out = unsafe { std::slice::from_raw_parts_mut(samples, frames * channels) };
    let delay = u64::try_from(streamed.delay_ms.load(Ordering::Relaxed))
        .ok()
        .map(Duration::from_millis);
    streamed
        .ring
        .pull(out, channels, u32::try_from(rate).unwrap_or(0), delay);
}

/// `context` is the `Vec<Image>` a decode collects into.
#[unsafe(no_mangle)]
extern "C" fn awr_decoded(
    context: *mut c_void,
    pts: i64,
    width: i32,
    height: i32,
    y: *const u8,
    y_stride: i32,
    u: *const u8,
    u_stride: i32,
    v: *const u8,
    v_stride: i32,
    matrix: i32,
    full_range: i32,
) {
    // SAFETY: `Decoder::decode` hands its `Vec<Image>` for the length of the call this is made
    // within.
    let images = unsafe { &mut *context.cast::<Vec<Image>>() };
    let (Ok(width), Ok(height), Ok(y_stride), Ok(u_stride), Ok(v_stride)) = (
        u32::try_from(width),
        u32::try_from(height),
        usize::try_from(y_stride),
        usize::try_from(u_stride),
        usize::try_from(v_stride),
    ) else {
        return;
    };
    let chroma_rows = height.div_ceil(2) as usize;
    // SAFETY: the shim's I420 planes, each its stride by its rows, alive through this call.
    let plane = |data: *const u8, stride: usize, rows: usize| unsafe {
        std::slice::from_raw_parts(data, stride * rows).to_vec()
    };
    let guessed = Color::guessed(height);
    let matrix = match matrix {
        1 => Matrix::Bt709,
        6 => Matrix::Bt601,
        9 => Matrix::Bt2020,
        // -1: the stream does not say, or says one no decoder here converts.
        _ => guessed.matrix,
    };
    images.push(Image {
        pts,
        width,
        height,
        planes: Planes::I420 {
            y: plane(y, y_stride, height as usize),
            y_stride,
            u: plane(u, u_stride, chroma_rows),
            u_stride,
            v: plane(v, v_stride, chroma_rows),
            v_stride,
        },
        color: Color {
            matrix,
            full_range: full_range != 0,
        },
    });
}

struct Completion(oneshot::Sender<Result<String, String>>);

impl Completion {
    fn raw() -> (*mut c_void, oneshot::Receiver<Result<String, String>>) {
        let (sender, receiver) = oneshot::channel();
        (Box::into_raw(Box::new(Completion(sender))).cast(), receiver)
    }
}

/// Waits for a completion. One the shim never answered (its connection closed under it) is a
/// failure, never a wait without end.
async fn completed(
    receiver: oneshot::Receiver<Result<String, String>>,
) -> Result<String, PeerConnectionError> {
    match receiver.await {
        Ok(answer) => answer.map_err(PeerConnectionError),
        Err(oneshot::Canceled) => Err(PeerConnectionError(
            "the connection closed before it answered".into(),
        )),
    }
}

struct Played(PlayedLevel);

struct Factory {
    raw: *mut ffi::AwrFactory,
    /// What its call and its cues would have played is told to, for a tone factory.
    _played: Option<(Box<Played>, Box<Played>)>,
    /// The OpenH264 its H.264 goes through (`awr_h264_*`), on Linux.
    _h264: Box<H264Library>,
}

// SAFETY: the shim's factory is WebRTC's, which is called from any thread through its proxies;
// the audio device module is reached on its own thread.
unsafe impl Send for Factory {}
// SAFETY: as above.
unsafe impl Sync for Factory {}

impl Drop for Factory {
    fn drop(&mut self) {
        // SAFETY: made by `awr_factory_create`, destroyed once, after every connection made of it
        // (each holds the factory's `Arc`).
        unsafe { ffi::awr_factory_destroy(self.raw) };
    }
}

/// A track of WebRTC's: a microphone opened here, or one a receiver plays. Its proxy runs each
/// call on its factory's signalling thread, so the track keeps the factory.
struct Track {
    raw: *mut ffi::AwrTrack,
    _factory: Arc<Factory>,
}

// SAFETY: WebRTC's tracks are reference counted and thread safe.
unsafe impl Send for Track {}
// SAFETY: as above.
unsafe impl Sync for Track {}

impl Drop for Track {
    fn drop(&mut self) {
        // SAFETY: made by the shim, destroyed once; WebRTC's own references keep the track itself
        // while a sender or receiver has it.
        unsafe { ffi::awr_track_destroy(self.raw) };
    }
}

impl Track {
    fn id(&self) -> String {
        let mut id = String::new();
        // SAFETY: a live track; `id` is the `String` `awr_string_set` writes.
        unsafe { ffi::awr_track_id(self.raw, (&raw mut id).cast()) };
        id
    }
}

struct Watching(FrameSink);

/// Watching a video track: its frames reach the sink until this is dropped, and none after.
pub struct VideoWatch {
    raw: *mut ffi::AwrSink,
    _watching: Box<Watching>,
    _track: Arc<Track>,
}

// SAFETY: the shim's watch is undone from any thread; the sink it calls is `Send + Sync`.
unsafe impl Send for VideoWatch {}
// SAFETY: as above; nothing is reached through a shared reference.
unsafe impl Sync for VideoWatch {}

impl Drop for VideoWatch {
    fn drop(&mut self) {
        // SAFETY: made by `awr_track_watch`, destroyed once, before the `Watching` it calls goes.
        unsafe { ffi::awr_sink_destroy(self.raw) };
    }
}

/// The tracks the engine names, by their ids.
#[derive(Default)]
struct Tracks(Mutex<HashMap<String, Arc<Track>>>);

impl Tracks {
    fn get(&self, id: &TrackId) -> Option<Arc<Track>> {
        self.0.lock().expect("tracks lock").get(&id.0).cloned()
    }

    fn put(&self, track: Track) -> TrackId {
        let id = track.id();
        self.0
            .lock()
            .expect("tracks lock")
            .entry(id.clone())
            .or_insert_with(|| Arc::new(track));
        TrackId(id)
    }

    fn remove(&self, id: &str) {
        self.0.lock().expect("tracks lock").remove(id);
    }
}

/// WebRTC for the call engine: the factory of the call's connections, and the tracks the engine
/// names.
pub struct WebRtc {
    call: Arc<Factory>,
    tracks: Arc<Tracks>,
    microphones: AtomicU64,
    cameras: AtomicU64,
    screens: AtomicU64,
}

/// Whether this system has the picker `ScreenChoice::System` opens.
pub fn screen_picker_available() -> bool {
    // SAFETY: reads nothing but the system's version.
    unsafe { ffi::awr_screen_picker_available() != 0 }
}

/// Whether this system lists screens and windows for a picker of the app's own
/// (`shareable_sources`): macOS, through WebRTC's capturers that need no ScreenCaptureKit; not
/// Linux, where only the portal's picker reaches a screen.
pub fn own_picker_available() -> bool {
    // SAFETY: reads nothing.
    unsafe { ffi::awr_own_picker_available() != 0 }
}

/// Every screen, then every window, a picker of the app's own may share, each with a picture of
/// it taken now, which macOS asks the user's permission for the first time; `None` where they
/// could not be listed. Takes a moment for each screen: call it off the UI thread.
pub fn shareable_sources() -> Option<Vec<Shareable>> {
    let mut sources = Vec::new();
    // SAFETY: `sources` is the `Vec<Shareable>` `awr_source` writes.
    let listed = unsafe { ffi::awr_list_sources((&raw mut sources).cast()) };
    (listed != 0).then_some(sources)
}

impl WebRtc {
    pub fn new(audio: Audio, speaker: Speaker, video: VideoCodecs) -> Result<Arc<Self>, String> {
        let (mode, hz, played) = match audio {
            Audio::System => (ffi::AWR_AUDIO_SYSTEM, 0.0, None),
            Audio::Tone { hz, played, cues } => (
                ffi::AWR_AUDIO_TONE,
                hz,
                Some((Box::new(Played(played)), Box::new(Played(cues)))),
            ),
            Audio::Room { hz, played, cues } => (
                ffi::AWR_AUDIO_ROOM,
                hz,
                Some((Box::new(Played(played)), Box::new(Played(cues)))),
            ),
        };
        let pointer = |played: &Played| (&raw const *played).cast_mut().cast::<c_void>();
        let (played_ptr, cues_ptr) = played.as_ref().map_or(
            (std::ptr::null_mut(), std::ptr::null_mut()),
            |(played, cues)| (pointer(played), pointer(cues)),
        );
        // SAFETY: `played` outlives the factory, which keeps it.
        let millis = |duration: Duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        let speaker = ffi::AwrSpeaker {
            wake_ms: millis(speaker.wake),
            keep_awake_ms: millis(speaker.keep_awake),
            start_limit_ms: millis(speaker.start_limit),
            end_grace_ms: millis(speaker.end_grace),
        };
        let (h264, video) = match video {
            VideoCodecs::All(h264) => (h264, ffi::AWR_VIDEO_ALL),
            VideoCodecs::H264Alone(h264) => (h264, ffi::AWR_VIDEO_H264_ALONE),
        };
        let h264 = Box::new(h264);
        let h264_ptr = (&raw const *h264).cast_mut().cast::<c_void>();
        // SAFETY: as `played`, `h264` outlives the factory, which keeps it.
        let raw = unsafe {
            ffi::awr_factory_create(mode, hz, played_ptr, cues_ptr, speaker, h264_ptr, video)
        };
        if raw.is_null() {
            return Err("WebRTC could not start".into());
        }
        Ok(Arc::new(Self {
            call: Arc::new(Factory {
                raw,
                _played: played,
                _h264: h264,
            }),
            tracks: Arc::default(),
            microphones: AtomicU64::new(0),
            cameras: AtomicU64::new(0),
            screens: AtomicU64::new(0),
        }))
    }

    /// A new track of the microphone, for `Engine::set_microphone`; `None` when WebRTC made none.
    pub fn open_microphone(&self) -> Option<TrackId> {
        let id = format!(
            "microphone-{}",
            self.microphones.fetch_add(1, Ordering::Relaxed)
        );
        // SAFETY: a live factory.
        let raw = unsafe { ffi::awr_factory_microphone(self.call.raw, AwrStr::of(&id)) };
        (!raw.is_null()).then(|| {
            self.tracks.put(Track {
                raw,
                _factory: self.call.clone(),
            })
        })
    }

    /// How loud the microphone is sent (`audio.inputVolume`): a gain over what it captures, 1 as
    /// captured, applied after its echo cancellation, noise suppression, and gain control.
    pub fn set_input_volume(&self, gain: f64) {
        // SAFETY: a live factory.
        unsafe { ffi::awr_factory_set_input_volume(self.call.raw, gain.max(0.0)) };
    }

    /// The cameras the system lists.
    pub fn cameras(&self) -> Vec<Device> {
        let mut cameras = Vec::new();
        // SAFETY: `cameras` is the `Vec<Device>` `awr_device` writes.
        unsafe { ffi::awr_cameras((&raw mut cameras).cast()) };
        cameras
    }

    /// A new camera track, for `Engine::start_source` with `MediaSource::Camera`, capturing until
    /// `close_track` and every sender let it go. Its id is new each time, as a track's must be.
    pub fn open_camera(&self, choice: &CameraChoice) -> Result<TrackId, CameraError> {
        let id = format!("camera-{}", self.cameras.fetch_add(1, Ordering::Relaxed));
        let raw = match choice {
            // SAFETY: a live factory.
            CameraChoice::Pattern => unsafe {
                ffi::awr_factory_pattern(self.call.raw, AwrStr::of(&id))
            },
            CameraChoice::Device(chosen) => self.open_device(&id, chosen.as_deref())?,
        };
        if raw.is_null() {
            return Err(CameraError::Failed("WebRTC made no track".into()));
        }
        Ok(self.tracks.put(Track {
            raw,
            _factory: self.call.clone(),
        }))
    }

    /// The chosen camera, else each other in the system's order, so one held by another program
    /// does not leave the user without the rest.
    fn open_device(
        &self,
        id: &str,
        chosen: Option<&str>,
    ) -> Result<*mut ffi::AwrTrack, CameraError> {
        let mut cameras = self.cameras();
        if cameras.is_empty() {
            return Err(CameraError::NoCamera);
        }
        if let Some(at) = chosen.and_then(|chosen| cameras.iter().position(|c| c.id == chosen)) {
            let camera = cameras.remove(at);
            cameras.insert(0, camera);
        }
        let mut failures = Vec::new();
        for camera in cameras {
            let mut error = String::new();
            // SAFETY: a live factory; `error` is the `String` `awr_string_set` writes.
            let raw = unsafe {
                ffi::awr_factory_camera(
                    self.call.raw,
                    AwrStr::of(id),
                    AwrStr::of(&camera.id),
                    (&raw mut error).cast(),
                )
            };
            if !raw.is_null() {
                return Ok(raw);
            }
            failures.push(format!("{}: {error}", camera.name));
        }
        Err(CameraError::Failed(failures.join("; ")))
    }

    /// A new screen track, for `Engine::start_source` with `MediaSource::Screen`: what the user
    /// picks in the system's picker, which opens now, the source they picked in the app's own, or
    /// the pattern, as `choice` says, encoded as `content` says.
    /// `events` hears whether they picked, and when the share ends from outside the app. `None`
    /// when WebRTC made no track.
    pub fn open_screen(
        &self,
        choice: ScreenChoice,
        content: ScreenContent,
        events: ShareEvents,
    ) -> Option<TrackId> {
        let id = format!("screen-{}", self.screens.fetch_add(1, Ordering::Relaxed));
        let events = Box::into_raw(Box::new(Sharing(events)));
        // SAFETY: a live factory; the shim owns `events` from here and hands it back through
        // `awr_share_done`.
        let (choice, source) = match choice {
            ScreenChoice::System => (ffi::AWR_SCREEN_SYSTEM, 0),
            ScreenChoice::Pattern => (ffi::AWR_SCREEN_PATTERN, 0),
            ScreenChoice::Source(SourceId {
                kind: SourceKind::Screen,
                id,
            }) => (ffi::AWR_SCREEN_DISPLAY, id),
            ScreenChoice::Source(SourceId {
                kind: SourceKind::Window,
                id,
            }) => (ffi::AWR_SCREEN_WINDOW, id),
        };
        let raw = unsafe {
            ffi::awr_factory_screen(
                self.call.raw,
                AwrStr::of(&id),
                choice,
                source,
                i32::from(content == ScreenContent::Motion),
                events.cast(),
            )
        };
        (!raw.is_null()).then(|| {
            self.tracks.put(Track {
                raw,
                _factory: self.call.clone(),
            })
        })
    }

    /// Watches a video track the engine names, this client's camera (`mirror`ed, as a preview of
    /// oneself is shown) or a received one, its frames scaled down to fit within `bound` where
    /// larger; `None` when no such video track is held.
    pub fn watch(
        &self,
        track: &TrackId,
        mirror: bool,
        bound: Option<(u32, u32)>,
        sink: FrameSink,
    ) -> Option<VideoWatch> {
        let (max_width, max_height) = bound.map_or((0, 0), |(width, height)| {
            (
                i32::try_from(width).unwrap_or(i32::MAX),
                i32::try_from(height).unwrap_or(i32::MAX),
            )
        });
        let track = self.tracks.get(track)?;
        let watching = Box::new(Watching(sink));
        // SAFETY: a live track; `watching` outlives the watch (`VideoWatch`'s drop).
        let raw = unsafe {
            ffi::awr_track_watch(
                track.raw,
                i32::from(mirror),
                max_width,
                max_height,
                (&raw const *watching).cast_mut().cast(),
            )
        };
        (!raw.is_null()).then(|| VideoWatch {
            raw,
            _watching: watching,
            _track: track,
        })
    }

    /// Plays a sound of the call, mono 16-bit samples at 48 kHz, once or, `looped`, over and
    /// over until stopped, mixed into what the call plays: through the call's speakers, and into
    /// the echo canceller's reference, which takes it out of what the microphone sends. The
    /// call's playout is kept running while a sound plays and for the [`Speaker`]'s
    /// `keep_awake` after, and started for one, waking the device first, so a sound given as the
    /// call ends is heard whole. Sounds that overlap are mixed, but at most two of one `sound`
    /// (the caller's number for it) at once: a third is not played, and answers `None`, as does
    /// a sound the speakers could not start for. A tone factory measures the sounds apart from
    /// what its call plays.
    pub fn play(&self, sound: u32, samples: &[i16], looped: bool) -> Option<Playing> {
        let sound = i32::try_from(sound).unwrap_or(i32::MAX);
        // SAFETY: a live factory; the shim copies the samples before it returns.
        let id = unsafe {
            ffi::awr_factory_play(
                self.call.raw,
                sound,
                samples.as_ptr(),
                samples.len(),
                i32::from(looped),
            )
        };
        NonZeroU64::new(id).map(Playing)
    }

    /// Stops a sound `play` started, if it still plays.
    pub fn stop_playing(&self, playing: Playing) {
        // SAFETY: a live factory.
        unsafe { ffi::awr_factory_stop_playing(self.call.raw, playing.0.get()) };
    }

    /// Lets a track this opened go once nothing sends it.
    pub fn close_track(&self, track: &TrackId) {
        self.tracks.remove(&track.0);
    }

    /// The microphones (`recording`) or the speakers the audio device module lists. PulseAudio's
    /// module lists the system's default first, as index 0, which is left out here, since
    /// choosing no device (`use_device` with `None`) is that; and it gives no device an id, so
    /// each is known by its name, which two devices may share.
    pub fn devices(&self, recording: bool) -> Vec<Device> {
        let mut devices: Vec<Device> = Vec::new();
        // SAFETY: a live factory; `devices` is the `Vec<Device>` `awr_device` writes.
        unsafe {
            ffi::awr_factory_devices(
                self.call.raw,
                i32::from(recording),
                (&raw mut devices).cast(),
            )
        };
        devices.retain(|device| device.index != 0);
        for device in &mut devices {
            if device.id.is_empty() {
                device.id.clone_from(&device.name);
            }
        }
        devices
    }

    /// Moves the microphone (`recording`) or the speakers to the device of that index, or the
    /// system's default; false when the module refused.
    pub fn use_device(&self, recording: bool, index: Option<u16>) -> bool {
        let index = index.map_or(-1, i32::from);
        // SAFETY: a live factory.
        unsafe { ffi::awr_factory_use_device(self.call.raw, i32::from(recording), index) != 0 }
    }

    /// What opens a media player's speaker on this factory: its sound mixed into what the
    /// factory plays, through the speakers `use_device` chose, as the cues of `play` are, and
    /// heard by the echo canceller, so a call's microphone does not send it.
    pub fn media_speaker(&self) -> OpenSpeaker {
        let factory = self.call.clone();
        Arc::new(move |ring: Arc<Ring>| {
            let streamed = Box::new(Streamed {
                ring,
                delay_ms: Arc::new(AtomicI64::new(-1)),
            });
            // SAFETY: a live factory; `streamed` outlives the stream (`MediaStream`'s drop).
            let id = unsafe {
                ffi::awr_factory_add_stream(factory.raw, (&raw const *streamed).cast_mut().cast())
            };
            (id != 0).then(|| {
                Box::new(MediaStream {
                    factory: factory.clone(),
                    id,
                    streamed,
                    asking: Mutex::new(None),
                }) as Box<dyn MediaSpeaker>
            })
        })
    }

    /// Whether the microphone device is open, which it is only while a call sends a microphone
    /// track (`open_microphone` makes the track, and opens nothing).
    pub fn recording(&self) -> bool {
        // SAFETY: a live factory.
        unsafe { ffi::awr_factory_recording(self.call.raw) != 0 }
    }
}

/// What a media stream is pulled with: the player's ring, and the device's delay as last asked
/// (`-1` where it did not say), which cannot be asked on the device's own thread, as the audio
/// device module holds its lock there.
struct Streamed {
    ring: Arc<Ring>,
    delay_ms: Arc<AtomicI64>,
}

/// How often a playing stream asks its device's delay, which changes when the device does.
const DELAY_ASKED_EVERY: Duration = Duration::from_millis(500);

/// A media player's sound, mixed into what a factory plays (`WebRtc::media_speaker`).
struct MediaStream {
    factory: Arc<Factory>,
    id: u64,
    streamed: Box<Streamed>,
    /// Stops the thread asking the device's delay while the stream plays.
    asking: Mutex<Option<Arc<AtomicBool>>>,
}

impl MediaStream {
    fn stop_asking(&self) {
        if let Some(stop) = self.asking.lock().expect("asking lock").take() {
            stop.store(true, Ordering::Release);
        }
    }
}

impl MediaSpeaker for MediaStream {
    fn set_active(&self, active: bool) {
        if active {
            let mut asking = self.asking.lock().expect("asking lock");
            if asking.is_none() {
                let stop = Arc::new(AtomicBool::new(false));
                *asking = Some(stop.clone());
                let factory = self.factory.clone();
                let delay = self.streamed.delay_ms.clone();
                let spawned = std::thread::Builder::new()
                    .name("aspen-media-delay".into())
                    .spawn(move || {
                        while !stop.load(Ordering::Acquire) {
                            // SAFETY: a live factory, which the thread holds.
                            let ms = unsafe { ffi::awr_factory_playout_delay_ms(factory.raw) };
                            delay.store(i64::from(ms), Ordering::Relaxed);
                            std::thread::sleep(DELAY_ASKED_EVERY);
                        }
                    });
                if let Err(error) = spawned {
                    log::warn!("the speaker's delay cannot be asked: {error}");
                }
            }
        } else {
            self.stop_asking();
        }
        // SAFETY: a live factory, and a stream of it.
        let started =
            unsafe { ffi::awr_factory_stream_active(self.factory.raw, self.id, i32::from(active)) };
        if active && started == 0 {
            log::warn!("the speakers could not start for a media player's sound");
        }
    }
}

impl Drop for MediaStream {
    fn drop(&mut self) {
        self.stop_asking();
        // SAFETY: a live factory; once this answers, `streamed` is pulled with no more.
        unsafe { ffi::awr_factory_remove_stream(self.factory.raw, self.id) };
    }
}

/// Owns the texts an `AwrIceServer` list points into for as long as the list is used.
struct Servers {
    urls: Vec<Vec<AwrStr>>,
    servers: Vec<AwrIceServer>,
}

impl Servers {
    fn of(servers: &[IceServer]) -> Self {
        let urls: Vec<Vec<AwrStr>> = servers
            .iter()
            .map(|server| server.urls.iter().map(|url| AwrStr::of(url)).collect())
            .collect();
        let servers = servers
            .iter()
            .zip(&urls)
            .map(|(server, urls)| AwrIceServer {
                urls: urls.as_ptr(),
                url_count: urls.len(),
                username: AwrStr::of(server.username.as_deref().unwrap_or("")),
                credential: AwrStr::of(server.credential.as_deref().unwrap_or("")),
            })
            .collect();
        Self { urls, servers }
    }
}

fn relay_only(configuration: &Configuration) -> i32 {
    i32::from(configuration.ice_transport_policy.as_deref() == Some("relay"))
}

#[async_trait]
impl PeerConnectionFactory for WebRtc {
    async fn create(
        &self,
        kind: PeerConnectionKind,
        configuration: Configuration,
        observer: Arc<dyn PeerConnectionObserver>,
    ) -> Result<Arc<dyn PeerConnection>, PeerConnectionError> {
        match kind {
            PeerConnectionKind::Call | PeerConnectionKind::Transfer => {}
            PeerConnectionKind::Capture => {
                return Err(PeerConnectionError(
                    "sharing from outside the call is not in this build yet".into(),
                ));
            }
        }
        let events = Box::into_raw(Box::new(PcEvents { observer }));
        let servers = Servers::of(&configuration.ice_servers);
        let mut error = String::new();
        // SAFETY: a live factory; the servers' texts live through the call; `events` lives until
        // the connection is destroyed (`Connection`'s drop).
        let raw = unsafe {
            ffi::awr_pc_create(
                self.call.raw,
                servers.servers.as_ptr(),
                servers.servers.len(),
                relay_only(&configuration),
                events.cast(),
                (&raw mut error).cast(),
            )
        };
        drop(servers.urls);
        if raw.is_null() {
            // SAFETY: made just above and handed to nothing that lives.
            drop(unsafe { Box::from_raw(events) });
            return Err(PeerConnectionError(error));
        }
        Ok(Arc::new(Connection {
            raw: RwLock::new(Some(Raw(raw))),
            events,
            tracks: self.tracks.clone(),
            received: Mutex::default(),
            _factory: self.call.clone(),
        }))
    }
}

struct PcEvents {
    observer: Arc<dyn PeerConnectionObserver>,
}

#[derive(Clone, Copy)]
struct Raw(*mut ffi::AwrPc);

// SAFETY: the shim's connection goes through WebRTC's proxies, which may be called from any
// thread.
unsafe impl Send for Raw {}
// SAFETY: as above.
unsafe impl Sync for Raw {}

/// One of WebRTC's peer connections. `close` destroys the shim's connection; every method after
/// it refuses, and `connection_state` answers `Closed`.
struct Connection {
    raw: RwLock<Option<Raw>>,
    events: *mut PcEvents,
    tracks: Arc<Tracks>,
    /// The receivers' tracks put in `tracks`, taken out again when the connection closes.
    received: Mutex<Vec<String>>,
    /// The factory lives as long as any connection or track made of it.
    _factory: Arc<Factory>,
}

// SAFETY: `raw` as `Raw`; `events` is only read by the shim's callbacks and freed in drop.
unsafe impl Send for Connection {}
// SAFETY: as above.
unsafe impl Sync for Connection {}

fn closed() -> PeerConnectionError {
    PeerConnectionError("the connection is closed".into())
}

impl Connection {
    /// Runs `call` with the live connection, holding it open meanwhile.
    fn with<T>(
        &self,
        call: impl FnOnce(*mut ffi::AwrPc) -> Result<T, PeerConnectionError>,
    ) -> Result<T, PeerConnectionError> {
        let held = self.raw.read().expect("connection lock");
        match *held {
            Some(Raw(raw)) => call(raw),
            None => Err(closed()),
        }
    }

    /// Runs a shim call that answers `true`, or `false` with its error written.
    fn checked(
        &self,
        call: impl FnOnce(*mut ffi::AwrPc, *mut c_void) -> i32,
    ) -> Result<(), PeerConnectionError> {
        self.with(|raw| {
            let mut error = String::new();
            if call(raw, (&raw mut error).cast()) != 0 {
                Ok(())
            } else {
                Err(PeerConnectionError(error))
            }
        })
    }

    async fn answered(
        &self,
        call: impl FnOnce(*mut ffi::AwrPc, *mut c_void),
    ) -> Result<String, PeerConnectionError> {
        let receiver = self.with(|raw| {
            let (completion, receiver) = Completion::raw();
            call(raw, completion);
            Ok(receiver)
        })?;
        completed(receiver).await
    }

    fn close_now(&self) {
        let taken = self.raw.write().expect("connection lock").take();
        if let Some(Raw(raw)) = taken {
            // SAFETY: made by `awr_pc_create`, destroyed once; no call is in flight (the write
            // lock waits for them).
            unsafe { ffi::awr_pc_destroy(raw) };
            for id in self.received.lock().expect("received lock").drain(..) {
                self.tracks.remove(&id);
            }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close_now();
        // SAFETY: made in `create`; the connection that called back with it is destroyed.
        drop(unsafe { Box::from_raw(self.events) });
    }
}

fn description_kind(kind: DescriptionKind) -> i32 {
    match kind {
        DescriptionKind::Offer => 0,
        DescriptionKind::Answer => 1,
        DescriptionKind::Rollback => 2,
    }
}

fn direction(direction: Direction) -> i32 {
    match direction {
        Direction::SendRecv => 0,
        Direction::SendOnly => 1,
        Direction::RecvOnly => 2,
        Direction::Inactive => 3,
    }
}

fn connection_state(state: i32) -> ConnectionState {
    match state {
        0 => ConnectionState::New,
        1 => ConnectionState::Connecting,
        2 => ConnectionState::Connected,
        3 => ConnectionState::Disconnected,
        4 => ConnectionState::Failed,
        _ => ConnectionState::Closed,
    }
}

fn channel_state(state: i32) -> DataChannelState {
    match state {
        0 => DataChannelState::Connecting,
        1 => DataChannelState::Open,
        2 => DataChannelState::Closing,
        _ => DataChannelState::Closed,
    }
}

/// The W3C's `RTCPriorityType` names, in WebRTC's order.
const PRIORITIES: [&str; 4] = ["very-low", "low", "medium", "high"];
/// The bitrate priority each of those stands for, as WebRTC's Java and Objective-C layers map
/// them.
const BITRATE_PRIORITIES: [f64; 4] = [0.5, 1.0, 2.0, 4.0];

fn priority_name(number: i32) -> Option<&'static str> {
    usize::try_from(number)
        .ok()
        .and_then(|index| PRIORITIES.get(index).copied())
}

fn priority_number(name: Option<&str>) -> i32 {
    name.and_then(|name| PRIORITIES.iter().position(|known| *known == name))
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(-1)
}

fn bitrate_priority_name(priority: f64) -> Option<&'static str> {
    BITRATE_PRIORITIES
        .iter()
        .position(|known| (*known - priority).abs() < f64::EPSILON)
        .and_then(|index| PRIORITIES.get(index).copied())
}

fn bitrate_priority(name: Option<&str>) -> f64 {
    name.and_then(|name| PRIORITIES.iter().position(|known| *known == name))
        .map_or(-1.0, |index| BITRATE_PRIORITIES[index])
}

/// The shim's encodings, pointing into `encodings`, which must outlive them.
fn encodings_of(encodings: &[SendEncoding]) -> Vec<AwrEncoding> {
    encodings
        .iter()
        .map(|encoding| AwrEncoding {
            rid: AwrStr::of(encoding.rid.as_deref().unwrap_or("")),
            active: encoding.active.map_or(-1, i32::from),
            max_bitrate: encoding.max_bitrate.map_or(-1, i64::from),
            max_framerate: encoding.max_framerate.unwrap_or(-1.0),
            scale_resolution_down_by: encoding.scale_resolution_down_by.unwrap_or(-1.0),
            network_priority: priority_number(encoding.network_priority.as_deref()),
            bitrate_priority: bitrate_priority(encoding.priority.as_deref()),
        })
        .collect()
}

#[async_trait]
impl PeerConnection for Connection {
    async fn create_offer(&self, ice_restart: bool) -> Result<String, PeerConnectionError> {
        self.answered(|raw, completion| {
            // SAFETY: a live connection; the shim answers `completion` once.
            unsafe { ffi::awr_pc_create_offer(raw, i32::from(ice_restart), completion) }
        })
        .await
    }

    async fn create_answer(&self) -> Result<String, PeerConnectionError> {
        self.answered(|raw, completion| {
            // SAFETY: as above.
            unsafe { ffi::awr_pc_create_answer(raw, completion) }
        })
        .await
    }

    async fn set_local_description(
        &self,
        description: SessionDescription,
    ) -> Result<(), PeerConnectionError> {
        self.answered(|raw, completion| {
            // SAFETY: as above; the SDP is read before the call returns.
            unsafe {
                ffi::awr_pc_set_local_description(
                    raw,
                    description_kind(description.kind),
                    AwrStr::of(&description.sdp),
                    completion,
                )
            }
        })
        .await
        .map(drop)
    }

    async fn set_remote_description(
        &self,
        description: SessionDescription,
    ) -> Result<(), PeerConnectionError> {
        self.answered(|raw, completion| {
            // SAFETY: as above.
            unsafe {
                ffi::awr_pc_set_remote_description(
                    raw,
                    description_kind(description.kind),
                    AwrStr::of(&description.sdp),
                    completion,
                )
            }
        })
        .await
        .map(drop)
    }

    async fn add_ice_candidate(&self, candidate: IceCandidate) -> Result<(), PeerConnectionError> {
        let mid = candidate.sdp_mid.unwrap_or_default();
        let index = candidate.sdp_m_line_index.map_or(0, i32::from);
        self.answered(|raw, completion| {
            // SAFETY: as above.
            unsafe {
                ffi::awr_pc_add_ice_candidate(
                    raw,
                    AwrStr::of(&mid),
                    index,
                    AwrStr::of(&candidate.candidate),
                    completion,
                )
            }
        })
        .await
        .map(drop)
    }

    async fn create_data_channel(
        &self,
        label: String,
        observer: Arc<dyn DataChannelObserver>,
    ) -> Result<Arc<dyn DataChannel>, PeerConnectionError> {
        let events = Box::new(DcEvents { observer });
        let events_ptr = (&raw const *events).cast_mut().cast::<c_void>();
        let raw = self.with(|raw| {
            let mut error = String::new();
            // SAFETY: a live connection; `events` is kept by the channel made of it.
            let made = unsafe {
                ffi::awr_pc_create_data_channel(
                    raw,
                    AwrStr::of(&label),
                    events_ptr,
                    (&raw mut error).cast(),
                )
            };
            if made.is_null() {
                Err(PeerConnectionError(error))
            } else {
                Ok(made)
            }
        })?;
        let channel = Channel::new(raw);
        *channel.events.lock().expect("channel lock") = Some(events);
        Ok(Arc::new(channel))
    }

    fn local_description(&self) -> Option<SessionDescription> {
        self.with(|raw| {
            let mut sdp = String::new();
            // SAFETY: a live connection; `sdp` is the `String` `awr_string_set` writes.
            let kind = unsafe { ffi::awr_pc_local_description(raw, (&raw mut sdp).cast()) };
            Ok(match kind {
                0 => Some(SessionDescription {
                    kind: DescriptionKind::Offer,
                    sdp,
                }),
                // A provisional answer is an answer to the engine, which makes none.
                1 | 3 => Some(SessionDescription {
                    kind: DescriptionKind::Answer,
                    sdp,
                }),
                2 => Some(SessionDescription {
                    kind: DescriptionKind::Rollback,
                    sdp: String::new(),
                }),
                _ => None,
            })
        })
        .ok()
        .flatten()
    }

    fn signaling_state(&self) -> SignalingState {
        self.with(|raw| {
            // SAFETY: a live connection.
            Ok(match unsafe { ffi::awr_pc_signaling_state(raw) } {
                0 => SignalingState::Stable,
                1 => SignalingState::HaveLocalOffer,
                2 => SignalingState::HaveLocalPranswer,
                3 => SignalingState::HaveRemoteOffer,
                4 => SignalingState::HaveRemotePranswer,
                _ => SignalingState::Closed,
            })
        })
        .unwrap_or(SignalingState::Closed)
    }

    async fn add_transceiver(
        &self,
        kind: MediaKind,
        track: Option<TrackId>,
        direction_wanted: Direction,
        stream_id: Option<String>,
        send_encodings: Vec<SendEncoding>,
    ) -> Result<TransceiverId, PeerConnectionError> {
        let track = match track {
            Some(id) => Some(
                self.tracks
                    .get(&id)
                    .ok_or_else(|| PeerConnectionError(format!("no track {}", id.0)))?,
            ),
            None => None,
        };
        let encodings = encodings_of(&send_encodings);
        let stream = stream_id.unwrap_or_default();
        self.with(|raw| {
            let mut error = String::new();
            // SAFETY: a live connection and track; the texts live through the call.
            let made = unsafe {
                ffi::awr_pc_add_transceiver(
                    raw,
                    match kind {
                        MediaKind::Audio => 0,
                        MediaKind::Video => 1,
                    },
                    track
                        .as_ref()
                        .map_or(std::ptr::null_mut(), |track| track.raw),
                    direction(direction_wanted),
                    AwrStr::of(&stream),
                    encodings.as_ptr(),
                    encodings.len(),
                    (&raw mut error).cast(),
                )
            };
            u32::try_from(made)
                .map(TransceiverId)
                .map_err(|_| PeerConnectionError(error))
        })
    }

    fn transceiver_mid(&self, transceiver: TransceiverId) -> Option<String> {
        self.with(|raw| {
            let mut mid = String::new();
            // SAFETY: a live connection; `mid` is the `String` `awr_string_set` writes.
            let found =
                unsafe { ffi::awr_pc_transceiver_mid(raw, transceiver.0, (&raw mut mid).cast()) };
            Ok((found != 0).then_some(mid))
        })
        .ok()
        .flatten()
    }

    fn transceiver_by_mid(&self, mid: &str) -> Option<TransceiverId> {
        self.with(|raw| {
            // SAFETY: a live connection.
            let found = unsafe { ffi::awr_pc_transceiver_by_mid(raw, AwrStr::of(mid)) };
            Ok(u32::try_from(found).ok().map(TransceiverId))
        })
        .ok()
        .flatten()
    }

    async fn set_direction(
        &self,
        transceiver: TransceiverId,
        direction_wanted: Direction,
    ) -> Result<(), PeerConnectionError> {
        self.checked(|raw, error| {
            // SAFETY: a live connection.
            unsafe {
                ffi::awr_pc_set_direction(raw, transceiver.0, direction(direction_wanted), error)
            }
        })
    }

    async fn stop_transceiver(
        &self,
        transceiver: TransceiverId,
    ) -> Result<(), PeerConnectionError> {
        self.checked(|raw, error| {
            // SAFETY: a live connection.
            unsafe { ffi::awr_pc_stop_transceiver(raw, transceiver.0, error) }
        })
    }

    async fn remove_track(&self, transceiver: TransceiverId) -> Result<(), PeerConnectionError> {
        self.checked(|raw, error| {
            // SAFETY: a live connection.
            unsafe { ffi::awr_pc_remove_track(raw, transceiver.0, error) }
        })
    }

    async fn replace_track(
        &self,
        transceiver: TransceiverId,
        track: Option<TrackId>,
    ) -> Result<(), PeerConnectionError> {
        let track = match track {
            Some(id) => Some(
                self.tracks
                    .get(&id)
                    .ok_or_else(|| PeerConnectionError(format!("no track {}", id.0)))?,
            ),
            None => None,
        };
        self.checked(|raw, error| {
            // SAFETY: a live connection and track.
            unsafe {
                ffi::awr_pc_replace_track(
                    raw,
                    transceiver.0,
                    track
                        .as_ref()
                        .map_or(std::ptr::null_mut(), |track| track.raw),
                    error,
                )
            }
        })
    }

    async fn sender_parameters(
        &self,
        transceiver: TransceiverId,
    ) -> Result<SenderParameters, PeerConnectionError> {
        let mut encodings: Vec<SendEncoding> = Vec::new();
        let out = (&raw mut encodings).cast::<c_void>();
        self.checked(|raw, error| {
            // SAFETY: a live connection; `out` is the `Vec<SendEncoding>` `awr_encoding` writes.
            unsafe { ffi::awr_pc_sender_parameters(raw, transceiver.0, out, error) }
        })?;
        // The shim keeps what it read for `set_sender_parameters`, so nothing else is carried.
        Ok(SenderParameters {
            encodings,
            rest: serde_json::Value::Null,
        })
    }

    async fn set_sender_parameters(
        &self,
        transceiver: TransceiverId,
        parameters: SenderParameters,
    ) -> Result<(), PeerConnectionError> {
        let encodings = encodings_of(&parameters.encodings);
        self.checked(|raw, error| {
            // SAFETY: a live connection; the encodings' texts live through the call.
            unsafe {
                ffi::awr_pc_set_sender_parameters(
                    raw,
                    transceiver.0,
                    encodings.as_ptr(),
                    encodings.len(),
                    error,
                )
            }
        })
    }

    fn receiver_track(&self, transceiver: TransceiverId) -> Option<TrackId> {
        self.with(|raw| {
            // SAFETY: a live connection.
            let track = unsafe { ffi::awr_pc_receiver_track(raw, transceiver.0) };
            if track.is_null() {
                return Ok(None);
            }
            let id = self.tracks.put(Track {
                raw: track,
                _factory: self._factory.clone(),
            });
            self.received
                .lock()
                .expect("received lock")
                .push(id.0.clone());
            Ok(Some(id))
        })
        .ok()
        .flatten()
    }

    async fn set_receiver_volume(
        &self,
        transceiver: TransceiverId,
        volume: f64,
    ) -> Result<(), PeerConnectionError> {
        self.checked(|raw, error| {
            // SAFETY: a live connection.
            unsafe { ffi::awr_pc_set_receiver_volume(raw, transceiver.0, volume, error) }
        })
    }

    async fn set_configuration(
        &self,
        configuration: Configuration,
    ) -> Result<(), PeerConnectionError> {
        let servers = Servers::of(&configuration.ice_servers);
        self.checked(|raw, error| {
            // SAFETY: a live connection; the servers' texts live through the call.
            unsafe {
                ffi::awr_pc_set_configuration(
                    raw,
                    servers.servers.as_ptr(),
                    servers.servers.len(),
                    relay_only(&configuration),
                    error,
                )
            }
        })
    }

    async fn stats(&self, of: StatsOf) -> Result<String, PeerConnectionError> {
        let (which, transceiver) = match of {
            StatsOf::Connection => (0, 0),
            StatsOf::Sender(transceiver) => (1, transceiver.0),
            StatsOf::Receiver(transceiver) => (2, transceiver.0),
        };
        self.answered(|raw, completion| {
            // SAFETY: a live connection; the shim answers `completion` once.
            unsafe { ffi::awr_pc_stats(raw, which, transceiver, completion) }
        })
        .await
    }

    fn connection_state(&self) -> ConnectionState {
        self.with(|raw| {
            // SAFETY: a live connection.
            Ok(connection_state(unsafe {
                ffi::awr_pc_connection_state(raw)
            }))
        })
        .unwrap_or(ConnectionState::Closed)
    }

    fn close(&self) {
        self.close_now();
    }
}

struct DcEvents {
    observer: Arc<dyn DataChannelObserver>,
}

/// One of WebRTC's data channels, with the reader the shim calls back.
struct Channel {
    raw: *mut ffi::AwrDc,
    events: Mutex<Option<Box<DcEvents>>>,
}

// SAFETY: WebRTC's data channels are proxied and called from any thread; `events` is read by the
// shim's callbacks only while the channel lives.
unsafe impl Send for Channel {}
// SAFETY: as above.
unsafe impl Sync for Channel {}

impl Channel {
    fn new(raw: *mut ffi::AwrDc) -> Self {
        Self {
            raw,
            events: Mutex::new(None),
        }
    }

    /// Sets the reader of a channel the other side opened.
    fn observe(&self, observer: Arc<dyn DataChannelObserver>) {
        let events = Box::new(DcEvents { observer });
        let pointer = (&raw const *events).cast_mut().cast::<c_void>();
        *self.events.lock().expect("channel lock") = Some(events);
        // SAFETY: a live channel; `events` is kept with it.
        unsafe { ffi::awr_dc_observe(self.raw, pointer) };
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        // SAFETY: made by the shim, destroyed once, which stops its callbacks before `events` goes.
        unsafe { ffi::awr_dc_destroy(self.raw) };
    }
}

impl DataChannel for Channel {
    fn send_binary(&self, data: Vec<u8>) -> Result<(), PeerConnectionError> {
        // SAFETY: a live channel; the bytes are copied before the call returns.
        let sent = unsafe { ffi::awr_dc_send(self.raw, 1, data.as_ptr(), data.len()) };
        (sent != 0)
            .then_some(())
            .ok_or_else(|| PeerConnectionError("the channel is not open".into()))
    }

    fn send_text(&self, text: String) -> Result<(), PeerConnectionError> {
        // SAFETY: as above.
        let sent = unsafe { ffi::awr_dc_send(self.raw, 0, text.as_ptr(), text.len()) };
        (sent != 0)
            .then_some(())
            .ok_or_else(|| PeerConnectionError("the channel is not open".into()))
    }

    fn buffered_amount(&self) -> u64 {
        // SAFETY: a live channel.
        unsafe { ffi::awr_dc_buffered_amount(self.raw) }
    }

    fn set_buffered_amount_low_threshold(&self, bytes: u64) {
        // SAFETY: a live channel.
        unsafe { ffi::awr_dc_set_low_threshold(self.raw, bytes) }
    }

    fn state(&self) -> DataChannelState {
        // SAFETY: a live channel.
        channel_state(unsafe { ffi::awr_dc_state(self.raw) })
    }

    fn close(&self) {
        // SAFETY: a live channel.
        unsafe { ffi::awr_dc_close(self.raw) }
    }
}

/// The library's own video decoders, outside any call: libvpx's VP8 and VP9, and dav1d's AV1.
pub struct LibraryDecoders;

impl VideoDecoders for LibraryDecoders {
    fn open(&self, params: &VideoCodecParameters) -> Result<Box<dyn VideoDecoder>, String> {
        let codec = match params.codec {
            CODEC_ID_VP8 => ffi::AWR_CODEC_VP8,
            CODEC_ID_VP9 => ffi::AWR_CODEC_VP9,
            CODEC_ID_AV1 => ffi::AWR_CODEC_AV1,
            other => return Err(format!("no decoder here reads {other}")),
        };
        let raw = Decoder::start(codec)?;
        Ok(Box::new(Decoder {
            raw,
            codec,
            params: params.clone(),
        }))
    }
}

struct Decoder {
    raw: *mut ffi::AwrDecoder,
    codec: i32,
    params: VideoCodecParameters,
}

// SAFETY: the library's decoder is used from one thread at a time, which may be any.
unsafe impl Send for Decoder {}

impl Decoder {
    fn start(codec: i32) -> Result<*mut ffi::AwrDecoder, String> {
        // SAFETY: any codec number; the shim answers null for one it lacks.
        let raw = unsafe { ffi::awr_decoder_create(codec) };
        if raw.is_null() {
            Err("the video decoder did not start".into())
        } else {
            Ok(raw)
        }
    }
}

impl VideoDecoder for Decoder {
    fn decode(&mut self, packet: &[u8], pts: i64) -> Result<Vec<Image>, String> {
        let mut images: Vec<Image> = Vec::new();
        let key = is_key(&self.params, packet);
        // SAFETY: a live decoder; `images` is the `Vec<Image>` `awr_decoded` writes, for the
        // length of this call.
        let decoded = unsafe {
            ffi::awr_decoder_decode(
                self.raw,
                packet.as_ptr(),
                packet.len(),
                pts,
                i32::from(key),
                (&raw mut images).cast(),
            )
        };
        if decoded == 0 {
            return Err("a packet did not decode".into());
        }
        Ok(images)
    }

    fn flush(&mut self) -> Vec<Image> {
        // libvpx and dav1d, as the library drives them, give each picture with its packet.
        Vec::new()
    }

    fn reset(&mut self) {
        match Decoder::start(self.codec) {
            Ok(raw) => {
                // SAFETY: made by `awr_decoder_create`, destroyed once.
                unsafe { ffi::awr_decoder_destroy(self.raw) };
                self.raw = raw;
            }
            Err(why) => log::warn!("a video decoder could not start again: {why}"),
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: made by `awr_decoder_create`, destroyed once.
        unsafe { ffi::awr_decoder_destroy(self.raw) };
    }
}

#[cfg(test)]
mod tests {
    use super::ffi;

    /// A shared screen is sent at its own size up to 4K, and scaled down with its shape kept
    /// within 3840 by 2160 where it is larger: by the conversion every captured frame takes.
    #[test]
    fn a_shared_screen_is_sent_within_4k() {
        let sent = |width: i32, height: i32| {
            let (mut sent_width, mut sent_height) = (0, 0);
            // SAFETY: writes the two sizes it is given and keeps neither.
            unsafe { ffi::awr_screen_sent_size(width, height, &mut sent_width, &mut sent_height) };
            (sent_width, sent_height)
        };
        for (captured, expected) in [
            // At or within the bound: as captured, an odd side too.
            ((1920, 1080), (1920, 1080)),
            ((1365, 767), (1365, 767)),
            ((3440, 1440), (3440, 1440)),
            ((3840, 2160), (3840, 2160)),
            // A 5K display, 8K, and Apple's 6K, each exactly 16:9.
            ((5120, 2880), (3840, 2160)),
            ((7680, 4320), (3840, 2160)),
            ((6016, 3384), (3840, 2160)),
            // Wider than 16:9: bound by the width.
            ((5120, 1440), (3840, 1080)),
            ((4096, 2160), (3840, 2024)),
            // Taller: bound by the height, each side rounded down to even.
            ((2160, 3840), (1214, 2160)),
            ((3840, 2161), (3838, 2160)),
        ] {
            assert_eq!(
                sent(captured.0, captured.1),
                expected,
                "captured at {captured:?}"
            );
        }
    }
}
