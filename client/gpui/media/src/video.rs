//! A file's picture: the decoders a build has, what they give, and which packets they can start
//! from.
//!
//! A player is handed its build's decoders ([`VideoDecoders`]): the WebRTC library's libvpx and
//! dav1d for VP8, VP9, and AV1 where the app links it, on Linux OpenH264 for H.264
//! ([`crate::openh264`]), and on macOS VideoToolbox for H.264 and HEVC
//! ([`crate::videotoolbox`]). A codec none of them decodes leaves the file unplayable (`Status::Failed`
//! with `PlayFailure::NoDecoder`, naming the codec), and the app says what becomes of it.

pub use symphonia::core::codecs::video::VideoCodecParameters;
/// The codecs a track may name, which a build's decoders choose by.
pub use symphonia::core::codecs::video::well_known as codecs;
use symphonia::core::codecs::video::well_known::extra_data::{
    VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG, VIDEO_EXTRA_DATA_ID_HEVC_DECODER_CONFIG,
};
use symphonia::core::codecs::video::well_known::{
    CODEC_ID_AV1, CODEC_ID_H264, CODEC_ID_HEVC, CODEC_ID_VP8, CODEC_ID_VP9,
};

/// A decoded picture, in the planes its decoder gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    /// The presentation timestamp handed in with the packet it came from.
    pub pts: i64,
    pub width: u32,
    pub height: u32,
    pub planes: Planes,
    pub color: Color,
}

/// A picture's samples. Strides are in bytes.
#[derive(Debug, Clone, PartialEq)]
pub enum Planes {
    /// 4:2:0 in three planes: Y, then U and V at half the width and height, rounded up.
    I420 {
        y: Vec<u8>,
        y_stride: usize,
        u: Vec<u8>,
        u_stride: usize,
        v: Vec<u8>,
        v_stride: usize,
    },
    /// 4:2:0 in two planes: Y, then U and V interleaved at half the height, rounded up.
    Nv12 {
        y: Vec<u8>,
        y_stride: usize,
        uv: Vec<u8>,
        uv_stride: usize,
    },
}

/// How a picture's samples map to colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub matrix: Matrix,
    /// Whether the samples use the whole range of their bits, rather than the studio range.
    pub full_range: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matrix {
    Bt601,
    Bt709,
    Bt2020,
}

impl Color {
    /// What a picture of `height` lines is most likely to be when its stream does not say, as
    /// browsers guess: BT.709 for high definition, BT.601 below it, in the studio range.
    pub fn guessed(height: u32) -> Color {
        Color {
            matrix: if height >= 720 {
                Matrix::Bt709
            } else {
                Matrix::Bt601
            },
            full_range: false,
        }
    }
}

/// A codec's decoder for one track.
pub trait VideoDecoder: Send {
    /// Decodes one packet, as the container holds it, stamped `pts`; answers the pictures that
    /// came out of the decoder, each stamped with the timestamp of the packet it was decoded
    /// from, in the order they are presented. A packet that does not decode is an error the
    /// player skips past to the next key frame.
    fn decode(&mut self, packet: &[u8], pts: i64) -> Result<Vec<Image>, String>;

    /// The pictures the decoder still holds at the end of the stream.
    fn flush(&mut self) -> Vec<Image>;

    /// Forgets what came before, as after a seek: the next packet is a key frame.
    fn reset(&mut self);
}

/// The video decoders a build has.
pub trait VideoDecoders: Send + Sync {
    /// A decoder for a track of these parameters, or why there is none.
    fn open(&self, params: &VideoCodecParameters) -> Result<Box<dyn VideoDecoder>, String>;
}

/// A build with no video decoders.
pub struct NoVideo;

impl VideoDecoders for NoVideo {
    fn open(&self, _: &VideoCodecParameters) -> Result<Box<dyn VideoDecoder>, String> {
        Err("this build decodes no video".into())
    }
}

/// The decoders of several sources, each tried in turn: the first that opens a track decodes it.
pub struct Chain(pub Vec<std::sync::Arc<dyn VideoDecoders>>);

impl VideoDecoders for Chain {
    fn open(&self, params: &VideoCodecParameters) -> Result<Box<dyn VideoDecoder>, String> {
        let mut refusals = Vec::new();
        for decoders in &self.0 {
            match decoders.open(params) {
                Ok(decoder) => return Ok(decoder),
                Err(why) => refusals.push(why),
            }
        }
        Err(if refusals.is_empty() {
            "this build decodes no video".into()
        } else {
            refusals.join("; ")
        })
    }
}

/// How many bytes each NAL unit's length takes in an H.264 or HEVC track's packets, from its
/// decoder configuration record; 4 where it does not say.
pub fn nal_length_size(params: &VideoCodecParameters) -> usize {
    params
        .extra_data
        .iter()
        .find_map(|extra| match extra.id {
            VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG if extra.data.len() > 4 => {
                Some(usize::from(extra.data[4] & 0b11) + 1)
            }
            VIDEO_EXTRA_DATA_ID_HEVC_DECODER_CONFIG if extra.data.len() > 21 => {
                Some(usize::from(extra.data[21] & 0b11) + 1)
            }
            _ => None,
        })
        .unwrap_or(4)
}

/// The NAL units of an H.264 or HEVC packet, each prefixed by its length in `length_size` bytes,
/// as MP4 and Matroska hold them; a unit that runs past the packet ends the list.
pub fn nal_units(packet: &[u8], length_size: usize) -> impl Iterator<Item = &[u8]> {
    let mut rest = packet;
    std::iter::from_fn(move || {
        if rest.len() < length_size || length_size == 0 {
            return None;
        }
        let length = rest[..length_size]
            .iter()
            .fold(0usize, |length, byte| (length << 8) | usize::from(*byte));
        let unit = rest.get(length_size..length_size + length)?;
        rest = &rest[length_size + length..];
        Some(unit)
    })
}

/// Whether a decoder can start from `packet`, a packet of a track of `params`: a key frame, an
/// H.264 IDR, or an HEVC random access point. Containers that do not say (Symphonia's packets do
/// not carry Matroska's key flag) are read for it; a codec this cannot read says no.
pub fn is_key(params: &VideoCodecParameters, packet: &[u8]) -> bool {
    match params.codec {
        CODEC_ID_VP8 => packet.first().is_some_and(|byte| byte & 1 == 0),
        CODEC_ID_VP9 => vp9_is_key(packet),
        CODEC_ID_AV1 => av1_is_key(packet),
        CODEC_ID_H264 => nal_units(packet, nal_length_size(params))
            .any(|unit| unit.first().is_some_and(|header| header & 0x1f == 5)),
        CODEC_ID_HEVC => nal_units(packet, nal_length_size(params)).any(|unit| {
            unit.first()
                .is_some_and(|header| (16..=21).contains(&((header >> 1) & 0x3f)))
        }),
        _ => false,
    }
}

/// VP9's uncompressed header (VP9 bitstream specification, section 6.2): frame marker, profile,
/// `show_existing_frame`, then `frame_type`, 0 for a key frame.
fn vp9_is_key(packet: &[u8]) -> bool {
    let Some(&byte) = packet.first() else {
        return false;
    };
    let bit = |at: u32| (byte >> (7 - at)) & 1;
    if bit(0) != 1 || bit(1) != 0 {
        return false;
    }
    let profile = bit(2) | (bit(3) << 1);
    // Profile 3 has a reserved zero bit after the profile.
    let at = if profile == 3 { 5 } else { 4 };
    let show_existing = bit(at);
    show_existing == 0 && bit(at + 1) == 0
}

/// Whether an AV1 temporal unit holds a sequence header and a key frame (AV1 bitstream
/// specification, sections 5.3 and 5.9.2), as a decoder starting there needs.
fn av1_is_key(packet: &[u8]) -> bool {
    let mut rest = packet;
    let mut sequence_header = false;
    while let Some(&header) = rest.first() {
        let kind = (header >> 3) & 0xf;
        let extension = header & 0b100 != 0;
        let has_size = header & 0b10 != 0;
        let mut at = 1 + usize::from(extension);
        let size = if has_size {
            let Some((size, read)) = leb128(rest.get(at..).unwrap_or_default()) else {
                return false;
            };
            at += read;
            size
        } else {
            rest.len().saturating_sub(at)
        };
        let Some(payload) = rest.get(at..at + size) else {
            return false;
        };
        match kind {
            // A sequence header.
            1 => sequence_header = true,
            // A frame header, or a frame: `show_existing_frame`, then `frame_type`, 0 for a key
            // frame, where the sequence header does not reduce the header to still pictures.
            3 | 6 => {
                let Some(&first) = payload.first() else {
                    return false;
                };
                let show_existing = first >> 7;
                let frame_type = (first >> 5) & 0b11;
                return sequence_header && show_existing == 0 && frame_type == 0;
            }
            _ => {}
        }
        rest = &rest[at + size..];
    }
    false
}

/// An unsigned LEB128 number, and how many bytes it took.
fn leb128(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0usize;
    for (index, byte) in bytes.iter().take(8).enumerate() {
        value |= usize::from(byte & 0x7f) << (index * 7);
        if byte & 0x80 == 0 {
            return Some((value, index + 1));
        }
    }
    None
}

/// `count` NAL units from `record` at `at`, each led by its length in two bytes, as a decoder
/// configuration record holds them; and where the next field starts.
fn counted_units(record: &[u8], mut at: usize, count: usize) -> Option<(Vec<&[u8]>, usize)> {
    let mut units = Vec::with_capacity(count);
    for _ in 0..count {
        let length = record.get(at..at + 2)?;
        let length = usize::from(u16::from_be_bytes([length[0], length[1]]));
        units.push(record.get(at + 2..at + 2 + length)?);
        at += 2 + length;
    }
    Some((units, at))
}

/// The parameter sets of an AVCDecoderConfigurationRecord (ISO/IEC 14496-15, 5.3.3.1): its
/// sequence parameter sets, then its picture parameter sets, each a NAL unit; `None` where the
/// record is malformed.
pub fn avc_parameter_sets(record: &[u8]) -> Option<Vec<&[u8]>> {
    let count = usize::from(record.get(5)? & 0x1f);
    let (mut units, at) = counted_units(record, 6, count)?;
    let (pictures, _) = counted_units(record, at + 1, usize::from(*record.get(at)?))?;
    units.extend(pictures);
    Some(units)
}

/// The parameter sets of an HEVCDecoderConfigurationRecord (ISO/IEC 14496-15, 8.3.3.1): the NAL
/// units of its arrays, in their order (video, sequence, and picture parameter sets, and SEI);
/// `None` where the record is malformed.
pub fn hevc_parameter_sets(record: &[u8]) -> Option<Vec<&[u8]>> {
    let arrays = *record.get(22)?;
    let mut at = 23;
    let mut units = Vec::new();
    for _ in 0..arrays {
        // `array_completeness`, a reserved bit, and `NAL_unit_type`, then `numNalus`.
        let count = record.get(at + 1..at + 3)?;
        let count = usize::from(u16::from_be_bytes([count[0], count[1]]));
        let (array, next) = counted_units(record, at + 3, count)?;
        units.extend(array);
        at = next;
    }
    Some(units)
}

/// An H.264 decoder configuration record's parameter sets, and the packets of the track,
/// rewritten from lengths to Annex B start codes, as OpenH264 takes them.
pub mod annex_b {
    use super::nal_units;

    const START: [u8; 4] = [0, 0, 0, 1];

    /// The parameter sets of an AVCDecoderConfigurationRecord ([`super::avc_parameter_sets`]),
    /// in Annex B; empty where the record is malformed.
    pub fn avc_parameter_sets(record: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in super::avc_parameter_sets(record).unwrap_or_default() {
            out.extend_from_slice(&START);
            out.extend_from_slice(unit);
        }
        out
    }

    /// `packet`, its units' lengths of `length_size` bytes made start codes.
    pub fn packet(packet: &[u8], length_size: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(packet.len() + 16);
        for unit in nal_units(packet, length_size) {
            out.extend_from_slice(&START);
            out.extend_from_slice(unit);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::open_fixture;
    use symphonia::core::codecs::CodecParameters;

    /// Whether each of a fixture's first packets of picture is a key frame.
    fn keys(name: &str, count: usize) -> Vec<bool> {
        let opened = open_fixture(name);
        let video = opened.info.video.unwrap();
        let mut format = opened.format;
        let params = match format
            .tracks()
            .iter()
            .find(|track| track.id == video.id)
            .and_then(|track| track.codec_params.clone())
        {
            Some(CodecParameters::Video(params)) => params,
            _ => panic!("no video"),
        };
        let mut keys = Vec::new();
        while keys.len() < count {
            let packet = format.next_packet().unwrap().unwrap();
            if packet.track_id == video.id {
                keys.push(is_key(&params, &packet.data));
            }
        }
        keys
    }

    #[test]
    fn the_first_picture_of_each_codec_is_a_key_frame_and_the_next_is_not() {
        for name in [
            "sync-h264.mp4",
            "sync-vp9.webm",
            "sync-vp8.webm",
            "sync-av1.webm",
            "flashes-hevc.mov",
        ] {
            assert_eq!(keys(name, 2), [true, false], "{name}");
        }
    }

    /// A fixture's video track's decoder configuration record.
    fn record(name: &str) -> Vec<u8> {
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
        params.extra_data[0].data.to_vec()
    }

    #[test]
    fn a_records_parameter_sets_are_its_units_in_order() {
        // An SPS (7) and a PPS (8).
        let avc = record("sync-h264.mp4");
        let units = avc_parameter_sets(&avc).unwrap();
        let kinds: Vec<u8> = units.iter().map(|unit| unit[0] & 0x1f).collect();
        assert_eq!(kinds, [7, 8]);
        // A VPS (32), an SPS (33), a PPS (34), and x265's SEI (39).
        let hevc = record("flashes-hevc.mov");
        let units = hevc_parameter_sets(&hevc).unwrap();
        let kinds: Vec<u8> = units.iter().map(|unit| (unit[0] >> 1) & 0x3f).collect();
        assert_eq!(kinds, [32, 33, 34, 39]);
        // A record cut short anywhere before its last unit's end is malformed, never read past
        // its end. (What follows the units, as High profile's chroma format does, is not read.)
        for name in ["sync-h264.mp4", "flashes-hevc.mov"] {
            let whole = record(name);
            let read = if name.ends_with(".mp4") {
                avc_parameter_sets
            } else {
                hevc_parameter_sets
            };
            let last = *read(&whole).unwrap().last().unwrap();
            let end = last.as_ptr() as usize - whole.as_ptr() as usize + last.len();
            for length in 0..end {
                assert_eq!(read(&whole[..length]), None, "{name} cut to {length}");
            }
        }
    }

    #[test]
    fn units_are_split_by_their_lengths() {
        let packet = [0, 0, 0, 2, 0x65, 1, 0, 0, 0, 1, 0x41];
        let units: Vec<&[u8]> = nal_units(&packet, 4).collect();
        assert_eq!(units, [&[0x65, 1][..], &[0x41][..]]);
        assert_eq!(
            annex_b::packet(&packet, 4),
            [0, 0, 0, 1, 0x65, 1, 0, 0, 0, 1, 0x41]
        );
        // A unit longer than what is left ends the list.
        assert_eq!(nal_units(&[0, 0, 0, 9, 1], 4).count(), 0);
    }
}
