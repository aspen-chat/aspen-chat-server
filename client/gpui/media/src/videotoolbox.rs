//! H.264 and HEVC on macOS: VideoToolbox, the system's decoder, which every Mac has, in hardware
//! where the Mac has it and in software otherwise, so it asks nothing of the reader.
//!
//! A track's decoder configuration record gives its parameter sets, from which Core Media makes
//! the stream's format; its packets go to VideoToolbox as the container holds them, each unit led
//! by its length, stamped with the packet's presentation timestamp, which each picture comes back
//! with. VideoToolbox gives pictures in the order they are decoded, so the decoder holds as many
//! as the stream's sequence parameter set says a picture may wait for ([`crate::sps`]) and gives
//! them by their stamps, in the order they are shown. They come as NV12, in the range the stream
//! says, with the matrix the decoder attaches.

use crate::sps::{h264_reorder_depth, hevc_reorder_depth};
use crate::video::{
    Color, Image, Matrix, Planes, VideoCodecParameters, VideoDecoder, VideoDecoders,
    avc_parameter_sets, codecs, hevc_parameter_sets, nal_length_size,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets,
    CMVideoFormatDescriptionCreateFromHEVCParameterSets, kCMBlockBufferAssureMemoryNowFlag,
    kCMFormatDescriptionExtension_FullRangeVideo, kCMTimeInvalid,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVImageBufferYCbCrMatrix_ITU_R_601_4,
    kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVImageBufferYCbCrMatrix_ITU_R_2020,
    kCVImageBufferYCbCrMatrixKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVReturnSuccess,
};
use objc2_video_toolbox::{
    VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionOutputCallbackRecord,
    VTDecompressionSession,
};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::{Mutex, PoisonError};
use symphonia::core::codecs::video::well_known::extra_data::{
    VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG, VIDEO_EXTRA_DATA_ID_HEVC_DECODER_CONFIG,
};

/// VideoToolbox's `kVTVideoDecoderMalfunctionErr`, noted for a picture the session decoded but
/// gave in a form the decoder did not ask for, or without its samples.
const MALFUNCTION: i32 = -12911;

/// The system's decoders of H.264 and HEVC.
pub struct VideoToolbox;

impl VideoDecoders for VideoToolbox {
    fn open(&self, params: &VideoCodecParameters) -> Result<Box<dyn VideoDecoder>, String> {
        let record_id = match params.codec {
            codecs::CODEC_ID_H264 => VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG,
            codecs::CODEC_ID_HEVC => VIDEO_EXTRA_DATA_ID_HEVC_DECODER_CONFIG,
            _ => return Err("VideoToolbox decodes H.264 and HEVC alone here".into()),
        };
        let record = params
            .extra_data
            .iter()
            .find(|extra| extra.id == record_id)
            .ok_or("the track has no decoder configuration record")?;
        let (format, depth) = format(params.codec == codecs::CODEC_ID_H264, &record.data, params)?;
        Ok(Box::new(Decoder::start(format, depth)?))
    }
}

/// The stream's format, from its decoder configuration record's parameter sets, and its reorder
/// depth, from its sequence parameter set.
fn format(
    h264: bool,
    record: &[u8],
    params: &VideoCodecParameters,
) -> Result<(CFRetained<CMFormatDescription>, usize), String> {
    let sets = if h264 {
        avc_parameter_sets(record)
    } else {
        // Core Media takes HEVC's video, sequence, and picture parameter sets (32 to 34) and SEI
        // (39 and 40), and refuses a record holding any other unit.
        hevc_parameter_sets(record).map(|units| {
            units
                .into_iter()
                .filter(|unit| {
                    unit.first()
                        .is_some_and(|header| matches!((header >> 1) & 0x3f, 32..=34 | 39 | 40))
                })
                .collect()
        })
    }
    .filter(|sets: &Vec<&[u8]>| !sets.is_empty())
    .ok_or("the track's decoder configuration record is malformed")?;
    let depth = sets
        .iter()
        .find_map(|set| {
            let header = *set.first()?;
            if h264 {
                (header & 0x1f == 7).then(|| h264_reorder_depth(set))?
            } else {
                ((header >> 1) & 0x3f == 33).then(|| hevc_reorder_depth(set))?
            }
        })
        .ok_or("the track's sequence parameter set is missing or malformed")?;
    let mut pointers: Vec<NonNull<u8>> =
        sets.iter().map(|set| NonNull::from(*set).cast()).collect();
    let mut sizes: Vec<usize> = sets.iter().map(|set| set.len()).collect();
    let length_size = i32::try_from(nal_length_size(params)).unwrap_or(4);
    let mut made: *const CMFormatDescription = ptr::null();
    // SAFETY: as many pointers as sizes, each into `record`, which outlives the call; Core Media
    // copies the sets into the description it makes.
    let status = unsafe {
        let pointers = NonNull::new_unchecked(pointers.as_mut_ptr());
        let sizes = NonNull::new_unchecked(sizes.as_mut_ptr());
        let out = NonNull::from(&mut made);
        if h264 {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                sets.len(),
                pointers,
                sizes,
                length_size,
                out,
            )
        } else {
            CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                None,
                sets.len(),
                pointers,
                sizes,
                length_size,
                None,
                out,
            )
        }
    };
    let made = NonNull::new(made.cast_mut())
        .filter(|_| status == 0)
        .ok_or_else(|| format!("Core Media refused the track's parameter sets ({status})"))?;
    // SAFETY: made by a Create function, so this holds its one reference.
    Ok((unsafe { CFRetained::from_raw(made) }, depth))
}

/// What the session's callback gives: each picture it decoded, and the first failure since the
/// decoder last looked.
#[derive(Default)]
struct Output {
    images: Vec<Image>,
    failed: Option<i32>,
}

struct Decoder {
    format: CFRetained<CMFormatDescription>,
    session: CFRetained<VTDecompressionSession>,
    /// Boxed, so the callback's pointer to it stays put while the session lives.
    output: Box<Mutex<Output>>,
    /// How many pictures one may wait for, decoded after it.
    depth: usize,
    /// The pictures decoded and not yet given, by stamp, then by when each came out.
    held: BTreeMap<(i64, u64), Image>,
    came_out: u64,
}

// SAFETY: VideoToolbox's sessions and Core Media's descriptions may be used from any thread, one
// at a time, which `&mut self` holds; the callback's state is behind a mutex.
unsafe impl Send for Decoder {}

impl Decoder {
    fn start(format: CFRetained<CMFormatDescription>, depth: usize) -> Result<Decoder, String> {
        let output = Box::new(Mutex::new(Output::default()));
        let session = session(&format, &output)?;
        Ok(Decoder {
            format,
            session,
            output,
            depth,
            held: BTreeMap::new(),
            came_out: 0,
        })
    }

    /// Holds `images`, and gives those no picture still to come can be shown before: all but
    /// the last `depth` held, or, with `all`, every one.
    fn reorder(&mut self, images: Vec<Image>, all: bool) -> Vec<Image> {
        for image in images {
            self.held.insert((image.pts, self.came_out), image);
            self.came_out += 1;
        }
        let keep = if all { 0 } else { self.depth };
        let mut given = Vec::new();
        while self.held.len() > keep
            && let Some((_, image)) = self.held.pop_first()
        {
            given.push(image);
        }
        given
    }

    fn take(&self) -> (Vec<Image>, Option<i32>) {
        let mut output = self.output.lock().unwrap_or_else(PoisonError::into_inner);
        (std::mem::take(&mut output.images), output.failed.take())
    }

    /// Has the session give every picture it holds, and waits for them.
    fn finish(&self) {
        // SAFETY: a live session.
        unsafe {
            self.session.finish_delayed_frames();
            self.session.wait_for_asynchronous_frames();
        }
    }
}

/// A session decoding `format` to NV12 in the stream's own range, calling back into `output`.
fn session(
    format: &CMFormatDescription,
    output: &Mutex<Output>,
) -> Result<CFRetained<VTDecompressionSession>, String> {
    // SAFETY: a key of format descriptions' extensions, a constant.
    let full_range = unsafe { format.extension(kCMFormatDescriptionExtension_FullRangeVideo) }
        .and_then(|value| value.downcast::<CFBoolean>().ok())
        .is_some_and(|value| value.as_bool());
    let pixels = if full_range {
        kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
    } else {
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
    };
    // Four characters, each below 0x80, so it fits.
    let pixels = CFNumber::new_i32(pixels as i32);
    // SAFETY: Core Video's key, a constant.
    let key = unsafe { kCVPixelBufferPixelFormatTypeKey };
    let attributes = CFDictionary::<CFString, CFNumber>::from_slices(&[key], &[&pixels]);
    let callback = VTDecompressionOutputCallbackRecord {
        decompressionOutputCallback: Some(decoded),
        decompressionOutputRefCon: ptr::from_ref(output).cast_mut().cast(),
    };
    let mut made: *mut VTDecompressionSession = ptr::null_mut();
    // SAFETY: `output` outlives the session, which `Decoder`'s drop invalidates before the box
    // goes; the callback record is copied.
    let status = unsafe {
        VTDecompressionSession::create(
            None,
            format,
            None,
            Some(attributes.as_opaque()),
            &callback,
            NonNull::from(&mut made),
        )
    };
    let made = NonNull::new(made)
        .filter(|_| status == 0)
        .ok_or_else(|| format!("VideoToolbox did not start a decoder ({status})"))?;
    // SAFETY: made by a Create function, so this holds its one reference.
    Ok(unsafe { CFRetained::from_raw(made) })
}

/// The session's callback: a picture decoded, or why there is none.
unsafe extern "C-unwind" fn decoded(
    output: *mut c_void,
    _frame: *mut c_void,
    status: i32,
    flags: VTDecodeInfoFlags,
    image: *mut CVImageBuffer,
    pts: CMTime,
    _duration: CMTime,
) {
    // SAFETY: the session's `Output`, which outlives it.
    let output = unsafe { &*output.cast::<Mutex<Output>>() };
    let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
    if status != 0 {
        output.failed.get_or_insert(status);
        return;
    }
    if flags.contains(VTDecodeInfoFlags::FrameDropped) {
        return;
    }
    // SAFETY: the session's picture, held for the length of the callback.
    match unsafe { image.as_ref() }.and_then(|image| copied(image, pts.value)) {
        Some(image) => output.images.push(image),
        None => {
            output.failed.get_or_insert(MALFUNCTION);
        }
    }
}

/// `image`'s planes, copied out of the session's buffer, which it reuses; `None` where it is not
/// the NV12 the session was asked for.
fn copied(image: &CVImageBuffer, pts: i64) -> Option<Image> {
    let format = CVPixelBufferGetPixelFormatType(image);
    let full_range = if format == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange {
        false
    } else if format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange {
        true
    } else {
        return None;
    };
    // SAFETY: a pixel buffer, read alone.
    if unsafe { CVPixelBufferLockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) }
        != kCVReturnSuccess
    {
        return None;
    }
    let plane = |index: usize| {
        let base = CVPixelBufferGetBaseAddressOfPlane(image, index).cast::<u8>();
        let stride = CVPixelBufferGetBytesPerRowOfPlane(image, index);
        let rows = CVPixelBufferGetHeightOfPlane(image, index);
        // SAFETY: the plane's rows, locked above until the unlock below.
        let samples = (!base.is_null())
            .then(|| unsafe { std::slice::from_raw_parts(base, stride * rows) }.to_vec());
        samples.map(|samples| (samples, stride))
    };
    let planes = plane(0).zip(plane(1));
    // SAFETY: locked above, with the same flags.
    unsafe { CVPixelBufferUnlockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) };
    let ((y, y_stride), (uv, uv_stride)) = planes?;
    let height = u32::try_from(CVPixelBufferGetHeight(image)).ok()?;
    Some(Image {
        pts,
        width: u32::try_from(CVPixelBufferGetWidth(image)).ok()?,
        height,
        planes: Planes::Nv12 {
            y,
            y_stride,
            uv,
            uv_stride,
        },
        color: Color {
            matrix: matrix(image).unwrap_or(Color::guessed(height).matrix),
            full_range,
        },
    })
}

/// The matrix the decoder attached to `image` from the stream's colour information, where it is
/// one a picture is drawn with.
fn matrix(image: &CVImageBuffer) -> Option<Matrix> {
    // SAFETY: Core Video's key, a constant; the attachment is copied, so it is held here.
    let attached = unsafe { image.attachment(kCVImageBufferYCbCrMatrixKey, ptr::null_mut()) }?;
    let attached: &CFType = &attached;
    // SAFETY: Core Video's constants.
    let known: [(&CFString, Matrix); 3] = unsafe {
        [
            (kCVImageBufferYCbCrMatrix_ITU_R_709_2, Matrix::Bt709),
            (kCVImageBufferYCbCrMatrix_ITU_R_601_4, Matrix::Bt601),
            (kCVImageBufferYCbCrMatrix_ITU_R_2020, Matrix::Bt2020),
        ]
    };
    known.into_iter().find_map(|(name, matrix)| {
        let name: &CFType = name;
        (name == attached).then_some(matrix)
    })
}

/// `packet`, stamped `pts`, as a sample of `format`.
fn sample(
    format: &CMFormatDescription,
    packet: &[u8],
    pts: i64,
) -> Result<CFRetained<CMSampleBuffer>, String> {
    let mut block: *mut CMBlockBuffer = ptr::null_mut();
    // SAFETY: a block of the packet's length, allocated by Core Media, which the sample holds, so
    // the decoder may keep it past this call.
    let status = unsafe {
        CMBlockBuffer::create_with_memory_block(
            None,
            ptr::null_mut(),
            packet.len(),
            None,
            ptr::null(),
            0,
            packet.len(),
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        )
    };
    let block = NonNull::new(block)
        .filter(|_| status == 0)
        .ok_or_else(|| format!("Core Media gave no block for a packet ({status})"))?;
    // SAFETY: made by a Create function, so this holds its one reference.
    let block = unsafe { CFRetained::from_raw(block) };
    let Some(bytes) = NonNull::new(packet.as_ptr().cast_mut()) else {
        return Err("an empty packet".into());
    };
    // SAFETY: the packet's bytes, read during the call, into the block of their length.
    let status =
        unsafe { CMBlockBuffer::replace_data_bytes(bytes.cast(), &block, 0, packet.len()) };
    if status != 0 {
        return Err(format!("Core Media did not take a packet ({status})"));
    }
    // SAFETY: Core Media's constant, and a time of any value and scale.
    let timing = unsafe {
        CMSampleTimingInfo {
            duration: kCMTimeInvalid,
            // The stamp is the decoder's alone, handed back with the picture, so its scale is any.
            presentationTimeStamp: CMTime::new(pts, 1),
            decodeTimeStamp: kCMTimeInvalid,
        }
    };
    let size = packet.len();
    let mut made: *mut CMSampleBuffer = ptr::null_mut();
    // SAFETY: one sample, of one timing and one size, each read during the call.
    let status = unsafe {
        CMSampleBuffer::create_ready(
            None,
            Some(&block),
            Some(format),
            1,
            1,
            &timing,
            1,
            &size,
            NonNull::from(&mut made),
        )
    };
    let made = NonNull::new(made)
        .filter(|_| status == 0)
        .ok_or_else(|| format!("Core Media made no sample of a packet ({status})"))?;
    // SAFETY: made by a Create function, so this holds its one reference.
    Ok(unsafe { CFRetained::from_raw(made) })
}

impl VideoDecoder for Decoder {
    fn decode(&mut self, packet: &[u8], pts: i64) -> Result<Vec<Image>, String> {
        let sample = sample(&self.format, packet, pts)?;
        // SAFETY: a live session and sample; no frame state is passed or read back. Without
        // asynchronous decompression, the packet's picture is called back before this returns.
        let status = unsafe {
            self.session.decode_frame(
                &sample,
                VTDecodeFrameFlags::empty(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        let (images, failed) = self.take();
        match (status, failed) {
            (0, None) => Ok(self.reorder(images, false)),
            (0, Some(status)) | (status, _) => {
                Err(format!("VideoToolbox refused a packet ({status})"))
            }
        }
    }

    fn flush(&mut self) -> Vec<Image> {
        self.finish();
        let (images, failed) = self.take();
        if let Some(status) = failed {
            log::info!("VideoToolbox held pictures it could not give ({status})");
        }
        self.reorder(images, true)
    }

    fn reset(&mut self) {
        // What the session and the order hold is dropped; the next packet, a key frame, needs
        // nothing before it.
        self.finish();
        self.take();
        self.held.clear();
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: a live session; once invalidated it calls back no more, so `output` may go.
        unsafe { self.session.invalidate() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{is_white, open_fixture, sync_offsets};
    use crate::video::is_key;
    use std::sync::Arc;
    use std::time::Duration;
    use symphonia::core::codecs::CodecParameters;
    use symphonia::core::formats::FormatReader;

    /// A fixture's demuxer, its video track's id, and the track's parameters.
    fn video(name: &str) -> (Box<dyn FormatReader>, u32, VideoCodecParameters) {
        let opened = open_fixture(name);
        let video = opened.info.video.unwrap();
        let params = match opened
            .format
            .tracks()
            .iter()
            .find(|track| track.id == video.id)
            .and_then(|track| track.codec_params.clone())
        {
            Some(CodecParameters::Video(params)) => params,
            _ => panic!("no video"),
        };
        (opened.format, video.id, params)
    }

    /// The pictures of a fixture's video from its `from`th packet on (counting from 1), decoded
    /// packet by packet, the decoder reset before that packet after decoding those before it,
    /// and then flushed; and the stamp of that packet. A `from` of 0 is every picture, with no
    /// reset.
    fn decoded(name: &str, from: usize) -> (Vec<Image>, Option<i64>) {
        let (mut format, track, params) = video(name);
        let mut decoder = VideoToolbox.open(&params).expect("a decoder");
        let mut images = Vec::new();
        let mut index = 0;
        let mut first = None;
        while let Ok(Some(packet)) = format.next_packet() {
            if packet.track_id != track {
                continue;
            }
            index += 1;
            if index == from {
                decoder.reset();
                assert!(is_key(&params, &packet.data), "{name}: {from} is no key");
            }
            let pictures = decoder
                .decode(&packet.data, packet.pts.get())
                .expect("decoded");
            if index >= from {
                first.get_or_insert(packet.pts.get());
                images.extend(pictures);
            }
        }
        images.extend(decoder.flush());
        (images, first)
    }

    #[test]
    fn each_picture_comes_out_in_the_order_it_is_shown() {
        // `sync-h264.mp4` has B-frames, which are decoded after the picture shown after them.
        for name in [
            "sync-h264.mp4",
            "sync-h264-index-last.mov",
            "flashes-hevc.mov",
        ] {
            let (images, _) = decoded(name, 0);
            assert_eq!(images.len(), 90, "{name}: three seconds at 30 a second");
            let stamps: Vec<i64> = images.iter().map(|image| image.pts).collect();
            assert!(stamps.is_sorted(), "{name}: {stamps:?}");
            let image = &images[0];
            assert_eq!((image.width, image.height), (64, 48), "{name}");
            assert!(matches!(image.planes, Planes::Nv12 { .. }), "{name}");
            assert!(
                !image.color.full_range,
                "{name}: x264's and x265's studio range"
            );
        }
    }

    #[test]
    fn a_reset_drops_what_the_decoder_held_and_decoding_goes_on_from_a_key_frame() {
        // The fixtures have a key frame every 30 pictures: the 31st packet is one.
        let (images, first) = decoded("sync-h264.mp4", 31);
        let first = first.unwrap();
        assert_eq!(
            images.len(),
            60,
            "the 60 pictures from the 31st packet's on"
        );
        assert!(
            images.iter().all(|image| image.pts >= first),
            "a picture from before the reset came out after it"
        );
    }

    #[test]
    fn each_picture_is_shown_when_the_sound_beside_it_is_heard() {
        for name in ["sync-h264.mp4", "sync-h264-index-last.mov"] {
            let offsets = sync_offsets(
                name,
                Arc::new(VideoToolbox),
                Duration::from_millis(60),
                is_white,
            );
            eprintln!("{name}: each flash's picture is {offsets:.3?} s from its beep");
            for offset in offsets {
                assert!(
                    offset.abs() < 0.010,
                    "{name}: a picture is {offset:.3} s from its sound"
                );
            }
        }
    }

    #[test]
    fn a_codec_it_does_not_decode_is_refused() {
        let (_, _, params) = video("sync-vp9.webm");
        let refused = VideoToolbox.open(&params).err().expect("refused");
        assert!(refused.contains("H.264 and HEVC"), "{refused}");
    }
}
