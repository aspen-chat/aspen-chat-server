//! H.264 on Linux: Cisco's build of OpenH264, a library the reader's device fetches from Cisco
//! itself, as Cisco's licence of its patents requires, loaded at run time (`openh264`'s
//! `libloading`). [`OpenH264::at`] loads it only where its SHA-256 is one of Cisco's releases the
//! `openh264` crate knows, so a library put in its place is refused rather than run.
//!
//! OpenH264 takes Annex B and gives pictures in the order they are shown, which for a stream
//! with B-frames is not the order its packets come in; it gives no stamp back. Each picture is
//! stamped with the earliest stamp of a packet still waiting for its picture, which is the
//! presentation order the decoder keeps.

use crate::video::{
    Color, Image, Planes, VideoCodecParameters, VideoDecoder, VideoDecoders, annex_b, codecs,
    nal_length_size,
};
use openh264::OpenH264API;
use openh264::decoder::{DecodedYUV, Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource as _;
use std::collections::BTreeSet;
use std::path::PathBuf;
use symphonia::core::codecs::video::well_known::extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG;

/// Cisco's library, at the path it was saved to.
pub struct OpenH264 {
    library: PathBuf,
}

impl OpenH264 {
    /// The library saved at `library`; checked as each track opens.
    pub fn at(library: PathBuf) -> OpenH264 {
        OpenH264 { library }
    }
}

impl VideoDecoders for OpenH264 {
    fn open(&self, params: &VideoCodecParameters) -> Result<Box<dyn VideoDecoder>, String> {
        if params.codec != codecs::CODEC_ID_H264 {
            return Err("OpenH264 decodes H.264 alone".into());
        }
        let parameter_sets = params
            .extra_data
            .iter()
            .find(|extra| extra.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG)
            .map(|extra| annex_b::avc_parameter_sets(&extra.data))
            .unwrap_or_default();
        let mut decoder = H264 {
            library: self.library.clone(),
            decoder: open(&self.library)?,
            length_size: nal_length_size(params),
            parameter_sets,
            waiting: BTreeSet::new(),
            sent_parameter_sets: false,
        };
        decoder.reset_state();
        Ok(Box::new(decoder))
    }
}

fn open(library: &PathBuf) -> Result<Decoder, String> {
    let api = OpenH264API::from_blob_path(library)
        .map_err(|why| format!("OpenH264 at {} was not loaded: {why}", library.display()))?;
    // Each decode gives a picture only once the decoder has the one shown next: flushing after
    // each would give B-frames' pictures out of their order.
    Decoder::with_api_config(api, DecoderConfig::new().flush_after_decode(Flush::NoFlush))
        .map_err(|why| format!("OpenH264 did not start: {why}"))
}

struct H264 {
    library: PathBuf,
    decoder: Decoder,
    length_size: usize,
    /// The stream's parameter sets in Annex B, from its decoder configuration record, sent before
    /// the first packet after each reset.
    parameter_sets: Vec<u8>,
    /// The stamps of the packets sent whose pictures have not come out.
    waiting: BTreeSet<i64>,
    sent_parameter_sets: bool,
}

impl H264 {
    fn reset_state(&mut self) {
        self.waiting.clear();
        self.sent_parameter_sets = false;
    }
}

impl VideoDecoder for H264 {
    fn decode(&mut self, packet: &[u8], pts: i64) -> Result<Vec<Image>, String> {
        let mut stream = Vec::with_capacity(packet.len() + self.parameter_sets.len() + 16);
        if !self.sent_parameter_sets {
            stream.extend_from_slice(&self.parameter_sets);
            self.sent_parameter_sets = true;
        }
        stream.extend(annex_b::packet(packet, self.length_size));
        self.waiting.insert(pts);
        let decoded = match self.decoder.decode(&stream) {
            Ok(decoded) => decoded,
            Err(why) => {
                self.waiting.remove(&pts);
                return Err(format!("OpenH264 refused a packet: {why}"));
            }
        };
        let Some(picture) = decoded else {
            return Ok(Vec::new());
        };
        // Stamped with the earliest stamp still waiting.
        let image = self.waiting.pop_first().map(|pts| image(&picture, pts));
        Ok(image.into_iter().collect())
    }

    fn flush(&mut self) -> Vec<Image> {
        let remaining = match self.decoder.flush_remaining() {
            Ok(remaining) => remaining,
            Err(why) => {
                log::info!("OpenH264 held pictures it could not give: {why}");
                return Vec::new();
            }
        };
        let mut waiting = std::mem::take(&mut self.waiting).into_iter();
        remaining
            .iter()
            .filter_map(|picture| waiting.next().map(|pts| image(picture, pts)))
            .collect()
    }

    fn reset(&mut self) {
        // OpenH264 has no way to drop what it holds but to start again.
        match open(&self.library) {
            Ok(decoder) => self.decoder = decoder,
            Err(why) => log::warn!("{why}; decoding on from where it was"),
        }
        self.reset_state();
    }
}

/// `picture`'s planes, copied out of the decoder's buffers, which its next decode reuses.
fn image(picture: &DecodedYUV<'_>, pts: i64) -> Image {
    let (width, height) = picture.dimensions();
    let (y_stride, u_stride, v_stride) = picture.strides();
    let chroma_rows = height.div_ceil(2);
    let rows = |plane: &[u8], stride: usize, rows: usize| {
        plane[..(stride * rows).min(plane.len())].to_vec()
    };
    Image {
        pts,
        width: width as u32,
        height: height as u32,
        planes: Planes::I420 {
            y: rows(picture.y(), y_stride, height),
            y_stride,
            u: rows(picture.u(), u_stride, chroma_rows),
            u_stride,
            v: rows(picture.v(), v_stride, chroma_rows),
            v_stride,
        },
        // OpenH264 does not say what the stream's colour information says.
        color: Color::guessed(height as u32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{is_white, sync_offsets};
    use std::sync::Arc;
    use std::time::Duration;

    /// Cisco's library, where `ASPEN_OPENH264` names it: a check of a build that has fetched it
    /// (`libopenh264-2.7.0-linux64.8.so` from `ciscobinary.openh264.org`).
    fn library() -> Option<PathBuf> {
        let library = std::env::var_os("ASPEN_OPENH264").map(PathBuf::from);
        if library.is_none() {
            eprintln!("ASPEN_OPENH264 names no OpenH264 library, so H.264 is not checked");
        }
        library
    }

    #[test]
    fn each_h264_picture_is_shown_when_the_sound_beside_it_is_heard() {
        let Some(library) = library() else {
            return;
        };
        for name in ["sync-h264.mp4", "sync-h264-index-last.mov"] {
            let offsets = sync_offsets(
                name,
                Arc::new(OpenH264::at(library.clone())),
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
    fn a_library_cisco_did_not_build_is_refused() {
        let fake = std::env::temp_dir().join(format!("not-openh264-{}.so", std::process::id()));
        std::fs::write(&fake, b"not a library").unwrap();
        let params = VideoCodecParameters {
            codec: codecs::CODEC_ID_H264,
            ..Default::default()
        };
        let opened = OpenH264::at(fake.clone()).open(&params);
        std::fs::remove_file(&fake).unwrap();
        assert!(opened.is_err(), "a library of unknown make was loaded");
    }
}
