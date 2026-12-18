//! H.264 in calls, through the library [`super::find`] chose: a decoder of the access units WebRTC
//! assembles and an encoder of the frames it sends, which the WebRTC shim's Linux factories offer
//! while a library is there (`aspen_client_webrtc`). Each opens the library afresh, checked as a
//! player's track is ([`super::load`]), so one removed since it was found is refused.
//!
//! A call offers H.264's baseline profiles alone (constrained baseline, what the voice server
//! offers and the capture helper sends), which have no B-frames: each access unit gives its
//! picture as it is decoded, in the order it came.

use super::{Found, load};
use openh264::decoder::{DecodedYUV, Decoder, DecoderConfig, Flush};
use openh264::encoder::{
    BitRate, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, Profile,
    RateControlMode, SpsPpsStrategy, UsageType,
};
use openh264::formats::YUVSource;
use openh264_sys2::{
    ENCODER_OPTION_BITRATE, ENCODER_OPTION_FRAME_RATE, SBitrateInfo, SPATIAL_LAYER_ALL,
};

/// One picture's planes, 4:2:0, borrowed: a decoder's until its next decode, or a frame given to
/// the encoder.
#[derive(Clone, Copy, Debug)]
pub struct Planes<'a> {
    pub width: usize,
    pub height: usize,
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
    pub y_stride: usize,
    pub u_stride: usize,
    pub v_stride: usize,
}

impl Planes<'_> {
    /// Whether each plane holds every row its stride and the picture's height say it has.
    fn whole(&self) -> bool {
        let chroma_rows = self.height.div_ceil(2);
        let chroma_width = self.width.div_ceil(2);
        self.y_stride >= self.width
            && self.u_stride >= chroma_width
            && self.v_stride >= chroma_width
            && self.y.len() >= self.y_stride * self.height
            && self.u.len() >= self.u_stride * chroma_rows
            && self.v.len() >= self.v_stride * chroma_rows
    }
}

impl YUVSource for Planes<'_> {
    fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    fn strides(&self) -> (usize, usize, usize) {
        (self.y_stride, self.u_stride, self.v_stride)
    }

    fn y(&self) -> &[u8] {
        self.y
    }

    fn u(&self) -> &[u8] {
        self.u
    }

    fn v(&self) -> &[u8] {
        self.v
    }
}

/// A decoder of one received H.264 stream.
pub struct CallDecoder {
    decoder: Decoder,
}

impl CallDecoder {
    pub fn open(found: &Found) -> Result<CallDecoder, String> {
        let (api, _) = load(&found.path, found.origin).map_err(|refusal| {
            format!(
                "OpenH264 at {} was not loaded: {refusal}",
                found.path.display()
            )
        })?;
        let decoder =
            Decoder::with_api_config(api, DecoderConfig::new().flush_after_decode(Flush::Flush))
                .map_err(|why| format!("OpenH264 did not start: {why}"))?;
        Ok(CallDecoder { decoder })
    }

    /// Decodes one access unit, in Annex B as WebRTC hands it over: its picture, or `None` where
    /// it gave none (parameter sets alone).
    pub fn decode(&mut self, access_unit: &[u8]) -> Result<Option<Picture<'_>>, String> {
        self.decoder
            .decode(access_unit)
            .map(|decoded| decoded.map(Picture))
            .map_err(|why| format!("OpenH264 refused an access unit: {why}"))
    }
}

/// A decoded picture, in the decoder's buffers until its next decode.
pub struct Picture<'a>(DecodedYUV<'a>);

impl Picture<'_> {
    pub fn planes(&self) -> Planes<'_> {
        let (width, height) = self.0.dimensions();
        let (y_stride, u_stride, v_stride) = self.0.strides();
        Planes {
            width,
            height,
            y: self.0.y(),
            u: self.0.u(),
            v: self.0.v(),
            y_stride,
            u_stride,
            v_stride,
        }
    }
}

/// What a sent stream is encoded for, as WebRTC configures its encoder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EncoderSettings {
    /// The most it may spend, in bit/s: the ceiling [`CallEncoder::set_rates`] works under.
    pub max_bps: u32,
    /// What it spends from the start, in bit/s.
    pub start_bps: u32,
    pub max_fps: f32,
    /// A shared screen, encoded for its detail, rather than a camera.
    pub screen: bool,
}

/// An encoded frame, borrowed until the next encode: its access unit in Annex B, and whether it
/// starts a stream a receiver can decode from (an IDR picture, led by its parameter sets).
#[derive(Clone, Copy, Debug)]
pub struct Encoded<'a> {
    pub access_unit: &'a [u8],
    pub keyframe: bool,
}

/// An encoder of one sent stream, at H.264's baseline profile: what the shim offers as constrained
/// baseline, since OpenH264 encodes no tool constrained baseline lacks.
pub struct CallEncoder {
    encoder: Encoder,
    out: Vec<u8>,
}

impl CallEncoder {
    pub fn open(found: &Found, settings: EncoderSettings) -> Result<CallEncoder, String> {
        let (api, _) = load(&found.path, found.origin).map_err(|refusal| {
            format!(
                "OpenH264 at {} was not loaded: {refusal}",
                found.path.display()
            )
        })?;
        // Made at its ceiling, which OpenH264 keeps as the most a layer may spend, then set to
        // what it starts at.
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(settings.max_bps.max(1)))
            .max_frame_rate(FrameRate::from_hz(settings.max_fps))
            .rate_control_mode(RateControlMode::Bitrate)
            .usage_type(if settings.screen {
                UsageType::ScreenContentRealTime
            } else {
                UsageType::CameraVideoRealTime
            })
            .profile(Profile::Baseline)
            .sps_pps_strategy(SpsPpsStrategy::ConstantId)
            // Keyframes only as the receivers ask for them (WebRTC's `Encode` with a key frame
            // type), as WebRTC's own encoders send them.
            .intra_frame_period(IntraFramePeriod::from_num_frames(0))
            .skip_frames(true)
            .num_threads(threads());
        let encoder = Encoder::with_api_config(api, config)
            .map_err(|why| format!("OpenH264 did not start encoding: {why}"))?;
        let mut encoder = CallEncoder {
            encoder,
            out: Vec::new(),
        };
        encoder.set_rates(settings.start_bps, settings.max_fps);
        Ok(encoder)
    }

    /// Encodes `frame`, as a keyframe where `keyframe` asks: `None` where the rate control
    /// skipped it.
    pub fn encode(
        &mut self,
        frame: &Planes<'_>,
        keyframe: bool,
    ) -> Result<Option<Encoded<'_>>, String> {
        if !frame.whole() {
            return Err(format!(
                "a {}×{} frame's planes are shorter than their strides say",
                frame.width, frame.height
            ));
        }
        if keyframe {
            self.encoder.force_intra_frame();
        }
        let stream = self
            .encoder
            .encode(frame)
            .map_err(|why| format!("OpenH264 refused a frame: {why}"))?;
        let keyframe = match stream.frame_type() {
            FrameType::Skip | FrameType::Invalid => return Ok(None),
            FrameType::IDR => true,
            FrameType::I | FrameType::P | FrameType::IPMixed => false,
        };
        self.out.clear();
        stream.write_vec(&mut self.out);
        if self.out.is_empty() {
            return Ok(None);
        }
        Ok(Some(Encoded {
            access_unit: &self.out,
            keyframe,
        }))
    }

    /// What it spends from now, in bit/s, at up to `fps` frames a second, as WebRTC's bandwidth
    /// estimate allocates. Before the first frame it takes effect with it.
    pub fn set_rates(&mut self, bps: u32, fps: f32) {
        let mut bitrate = SBitrateInfo {
            iLayer: SPATIAL_LAYER_ALL,
            iBitrate: i32::try_from(bps).unwrap_or(i32::MAX),
        };
        let mut fps = fps;
        // SAFETY: each option is given the type OpenH264 reads for it, alive for the call.
        unsafe {
            let raw = self.encoder.raw_api();
            raw.set_option(ENCODER_OPTION_BITRATE, (&raw mut bitrate).cast());
            raw.set_option(ENCODER_OPTION_FRAME_RATE, (&raw mut fps).cast());
        }
    }
}

/// OpenH264's threads for a stream: one per core it can use, up to four, leaving the rest to the
/// other encoders and the app.
fn threads() -> u16 {
    std::thread::available_parallelism()
        .map_or(1, |cores| cores.get().saturating_sub(1))
        .clamp(1, 4) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openh264::Origin;
    use std::path::PathBuf;

    /// Cisco's library, where `ASPEN_OPENH264` names it (see `openh264`'s tests).
    fn found() -> Option<Found> {
        let Some(path) = std::env::var_os("ASPEN_OPENH264").map(PathBuf::from) else {
            eprintln!("ASPEN_OPENH264 names no OpenH264 library, so calls' H.264 is not checked");
            return None;
        };
        let version = crate::openh264::check(&path, Origin::Cisco).expect("Cisco's library");
        Some(Found {
            path,
            origin: Origin::Cisco,
            version,
        })
    }

    /// The profile and constraint flags of the first sequence parameter set in `access_unit`, an
    /// Annex B stream: the two bytes after its NAL header.
    fn profile(access_unit: &[u8]) -> Option<(u8, u8)> {
        access_unit
            .windows(6)
            .find_map(|w| (w[..3] == [0, 0, 1] && w[3] & 0x1f == 7).then_some((w[4], w[5])))
    }

    /// A grey frame with a bright square at `x`.
    fn frame(width: usize, height: usize, x: usize) -> (Vec<u8>, Vec<u8>) {
        let mut y = vec![64u8; width * height];
        for row in 0..height.min(32) {
            for column in x..(x + 32).min(width) {
                y[row * width + column] = 235;
            }
        }
        let chroma = vec![128u8; width.div_ceil(2) * height.div_ceil(2)];
        (y, chroma)
    }

    #[test]
    fn what_the_encoder_sends_the_decoder_draws() {
        let Some(found) = found() else {
            return;
        };
        // Of no whole number of macroblocks, so the stream's picture is cropped to it.
        let (width, height) = (642, 362);
        let mut encoder = CallEncoder::open(
            &found,
            EncoderSettings {
                max_bps: 2_000_000,
                start_bps: 1_000_000,
                max_fps: 30.,
                screen: false,
            },
        )
        .expect("an encoder");
        let mut decoder = CallDecoder::open(&found).expect("a decoder");
        let mut keyframes = 0;
        let mut drawn = 0;
        for index in 0..30 {
            let (y, chroma) = frame(width, height, index * 8);
            let planes = Planes {
                width,
                height,
                y: &y,
                u: &chroma,
                v: &chroma,
                y_stride: width,
                u_stride: width.div_ceil(2),
                v_stride: width.div_ceil(2),
            };
            let Some(encoded) = encoder
                .encode(&planes, index == 0 || index == 20)
                .expect("encoded")
            else {
                continue;
            };
            keyframes += usize::from(encoded.keyframe);
            let access_unit = encoded.access_unit.to_vec();
            if encoded.keyframe {
                // Constrained baseline, as the capture connection offers and every viewer
                // decodes: profile_idc 66 with constraint_set1_flag.
                let (profile_idc, constraints) =
                    profile(&access_unit).expect("a keyframe carries its parameter sets");
                assert_eq!(profile_idc, 66, "frame {index}: baseline");
                assert_ne!(constraints & 0x40, 0, "frame {index}: constrained");
            }
            if let Some(picture) = decoder.decode(&access_unit).expect("decoded") {
                let picture = picture.planes();
                assert_eq!((picture.width, picture.height), (width, height));
                // The square's row is bright where it was drawn.
                let at = index * 8 + 16;
                if at < width {
                    assert!(picture.y[8 * picture.y_stride + at] > 180, "frame {index}");
                }
                drawn += 1;
            }
        }
        assert_eq!(keyframes, 2, "a keyframe each time one was asked for");
        assert!(drawn >= 25, "{drawn} of 30 frames were drawn");
    }

    #[test]
    fn a_frame_shorter_than_its_strides_say_is_refused_not_read() {
        let Some(found) = found() else {
            return;
        };
        let mut encoder = CallEncoder::open(
            &found,
            EncoderSettings {
                max_bps: 1_000_000,
                start_bps: 500_000,
                max_fps: 30.,
                screen: true,
            },
        )
        .expect("an encoder");
        let short = vec![0u8; 16];
        let planes = Planes {
            width: 64,
            height: 64,
            y: &short,
            u: &short,
            v: &short,
            y_stride: 64,
            u_stride: 32,
            v_stride: 32,
        };
        assert!(encoder.encode(&planes, true).is_err());
    }
}
