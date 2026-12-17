//! How many pictures an H.264 or HEVC stream may decode before the one shown next: the depth a
//! decoder that gives pictures in the order they are decoded must hold them to, to give them in
//! the order they are shown. Read from the stream's sequence parameter set, as ITU-T H.264 and
//! H.265 lay it out (section 7.3.2.1.1 of each, and H.264's Annex E for its VUI).

/// The bits of a NAL unit's payload, its emulation prevention bytes taken out (H.264 7.4.1).
struct Bits {
    bytes: Vec<u8>,
    at: usize,
}

impl Bits {
    /// The payload of `unit`, past a NAL unit header of `header` bytes.
    fn of(unit: &[u8], header: usize) -> Option<Bits> {
        let mut bytes = Vec::with_capacity(unit.len());
        let mut zeros = 0;
        for &byte in unit.get(header..)? {
            if zeros >= 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            bytes.push(byte);
        }
        Some(Bits { bytes, at: 0 })
    }

    fn bit(&mut self) -> Option<u32> {
        let byte = self.bytes.get(self.at / 8)?;
        let bit = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(u32::from(bit))
    }

    /// `u(n)`.
    fn bits(&mut self, count: u32) -> Option<u32> {
        (0..count).try_fold(0, |value, _| Some((value << 1) | self.bit()?))
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        self.at += count;
        (self.at <= self.bytes.len() * 8).then_some(())
    }

    /// `ue(v)`: an unsigned Exp-Golomb number.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.bits(zeros)?)
    }

    /// `se(v)`: a signed Exp-Golomb number.
    fn se(&mut self) -> Option<i32> {
        let code = self.ue()?;
        let magnitude = i32::try_from(code.div_ceil(2)).ok()?;
        Some(if code % 2 == 1 { magnitude } else { -magnitude })
    }
}

/// The profiles whose sequence parameter sets carry chroma format, bit depths, and scaling
/// matrices (H.264 7.3.2.1.1).
const HIGH_PROFILES: [u32; 13] = [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135];

/// The reorder depth an H.264 sequence parameter set (`unit`, with its NAL header) says: its
/// VUI's `max_num_reorder_frames` where it has one, or what H.264 infers in its place (E.2.1):
/// none for the intra profiles, otherwise as many frames as the level's decoded picture buffer
/// holds of its size. `None` where the set is malformed.
pub fn h264_reorder_depth(unit: &[u8]) -> Option<usize> {
    let mut bits = Bits::of(unit, 1)?;
    let profile = bits.bits(8)?;
    let constraints = bits.bits(8)?;
    let level = bits.bits(8)?;
    bits.ue()?;
    if HIGH_PROFILES.contains(&profile) {
        let chroma_format = bits.ue()?;
        if chroma_format == 3 {
            bits.skip(1)?;
        }
        bits.ue()?;
        bits.ue()?;
        bits.skip(1)?;
        if bits.bit()? == 1 {
            let lists = if chroma_format == 3 { 12 } else { 8 };
            for list in 0..lists {
                if bits.bit()? == 1 {
                    scaling_list(&mut bits, if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    bits.ue()?;
    match bits.ue()? {
        0 => {
            bits.ue()?;
        }
        1 => {
            bits.skip(1)?;
            bits.se()?;
            bits.se()?;
            for _ in 0..bits.ue()? {
                bits.se()?;
            }
        }
        _ => {}
    }
    bits.ue()?;
    bits.skip(1)?;
    let width_in_mbs = bits.ue()? + 1;
    let height_in_map_units = bits.ue()? + 1;
    let frame_mbs_only = bits.bit()?;
    if frame_mbs_only == 0 {
        bits.skip(1)?;
    }
    bits.skip(1)?;
    if bits.bit()? == 1 {
        for _ in 0..4 {
            bits.ue()?;
        }
    }
    if bits.bit()? == 1
        && let Some(depth) = vui_reorder_depth(&mut bits)?
    {
        return Some(depth);
    }
    // constraint_set3_flag on an intra profile: no picture waits for a later one.
    let intra = matches!(profile, 44 | 86 | 100 | 110 | 122 | 244) && constraints & 0x10 != 0;
    if intra {
        return Some(0);
    }
    let level_1b = level == 11 && constraints & 0x10 != 0 && matches!(profile, 66 | 77 | 88);
    let frame_mbs = width_in_mbs * (2 - frame_mbs_only) * height_in_map_units;
    Some(((max_dpb_mbs(if level_1b { 9 } else { level })? / frame_mbs.max(1)) as usize).min(16))
}

/// A scaling list's deltas, skipped (H.264 7.3.2.1.1.1).
fn scaling_list(bits: &mut Bits, size: usize) -> Option<()> {
    let mut next = 8;
    for _ in 0..size {
        if next != 0 {
            next = (8 + bits.se()? + 256) % 256;
            if next == 0 {
                break;
            }
        }
    }
    Some(())
}

/// The VUI's `max_num_reorder_frames`, where its bitstream restriction is there (H.264 E.1.1).
fn vui_reorder_depth(bits: &mut Bits) -> Option<Option<usize>> {
    if bits.bit()? == 1 && bits.bits(8)? == 255 {
        bits.skip(32)?;
    }
    if bits.bit()? == 1 {
        bits.skip(1)?;
    }
    if bits.bit()? == 1 {
        bits.skip(4)?;
        if bits.bit()? == 1 {
            bits.skip(24)?;
        }
    }
    if bits.bit()? == 1 {
        bits.ue()?;
        bits.ue()?;
    }
    if bits.bit()? == 1 {
        bits.skip(65)?;
    }
    let nal_hrd = bits.bit()? == 1;
    if nal_hrd {
        hrd(bits)?;
    }
    let vcl_hrd = bits.bit()? == 1;
    if vcl_hrd {
        hrd(bits)?;
    }
    if nal_hrd || vcl_hrd {
        bits.skip(1)?;
    }
    bits.skip(1)?;
    if bits.bit()? == 0 {
        return Some(None);
    }
    bits.skip(1)?;
    for _ in 0..4 {
        bits.ue()?;
    }
    Some(Some(bits.ue()? as usize))
}

/// HRD parameters, skipped (H.264 E.1.2).
fn hrd(bits: &mut Bits) -> Option<()> {
    let count = bits.ue()? + 1;
    bits.skip(8)?;
    for _ in 0..count {
        bits.ue()?;
        bits.ue()?;
        bits.skip(1)?;
    }
    bits.skip(20)
}

/// `MaxDpbMbs` of `level_idc` (H.264 table A-1), `9` standing for level 1b.
fn max_dpb_mbs(level: u32) -> Option<u32> {
    Some(match level {
        9..=10 => 396,
        11 => 900,
        12 | 13 | 20 => 2376,
        21 => 4752,
        22 | 30 => 8100,
        31 => 18000,
        32 => 20480,
        40 | 41 => 32768,
        42 => 34816,
        50 => 110400,
        51 | 52 => 184320,
        60..=62 => 696320,
        _ => return None,
    })
}

/// The reorder depth an HEVC sequence parameter set (`unit`, with its NAL header) says: its
/// highest sub-layer's `sps_max_num_reorder_pics` (H.265 7.3.2.2.1). `None` where the set is
/// malformed.
pub fn hevc_reorder_depth(unit: &[u8]) -> Option<usize> {
    let mut bits = Bits::of(unit, 2)?;
    bits.skip(4)?;
    let sub_layers = bits.bits(3)? as usize;
    bits.skip(1)?;
    // profile_tier_level (7.3.3): the general profile and level, then each sub-layer's.
    bits.skip(96)?;
    let mut present = Vec::with_capacity(sub_layers);
    for _ in 0..sub_layers {
        present.push((bits.bit()? == 1, bits.bit()? == 1));
    }
    if sub_layers > 0 {
        bits.skip(2 * (8 - sub_layers))?;
    }
    for (profile, level) in present {
        if profile {
            bits.skip(88)?;
        }
        if level {
            bits.skip(8)?;
        }
    }
    bits.ue()?;
    if bits.ue()? == 3 {
        bits.skip(1)?;
    }
    bits.ue()?;
    bits.ue()?;
    if bits.bit()? == 1 {
        for _ in 0..4 {
            bits.ue()?;
        }
    }
    bits.ue()?;
    bits.ue()?;
    bits.ue()?;
    let each = bits.bit()? == 1;
    let mut depth = 0;
    for _ in (if each { 0 } else { sub_layers })..=sub_layers {
        bits.ue()?;
        depth = bits.ue()? as usize;
        bits.ue()?;
    }
    Some(depth)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::open_fixture;
    use crate::video::{avc_parameter_sets, hevc_parameter_sets};
    use symphonia::core::codecs::CodecParameters;

    fn record(name: &str) -> Vec<u8> {
        let opened = open_fixture(name);
        let video = opened.info.video.unwrap();
        match opened
            .format
            .tracks()
            .iter()
            .find(|track| track.id == video.id)
            .and_then(|track| track.codec_params.clone())
        {
            Some(CodecParameters::Video(params)) => params.extra_data[0].data.to_vec(),
            _ => panic!("no video"),
        }
    }

    #[test]
    fn a_streams_reorder_depth_is_read_from_its_sequence_parameter_set() {
        // x264, saying in its VUI how far its B-frames reach; x265, in its SPS.
        for name in ["sync-h264.mp4", "sync-h264-index-last.mov"] {
            let avc = record(name);
            let sps = avc_parameter_sets(&avc).unwrap()[0];
            assert_eq!(h264_reorder_depth(sps), Some(2), "{name}");
        }
        let hevc = record("flashes-hevc.mov");
        let units = hevc_parameter_sets(&hevc).unwrap();
        let sps = units
            .iter()
            .find(|unit| (unit[0] >> 1) & 0x3f == 33)
            .unwrap();
        assert_eq!(hevc_reorder_depth(sps), Some(2));
    }

    /// An SPS of Baseline at `level` for a picture of `width` by `height` macroblocks with no
    /// VUI, written bit by bit.
    fn baseline_without_vui(level: u8, width: u32, height: u32) -> Vec<u8> {
        let mut bits = String::new();
        let ue = |bits: &mut String, value: u32| {
            let code = value + 1;
            let length = 32 - code.leading_zeros();
            bits.push_str(&"0".repeat(length as usize - 1));
            bits.push_str(&format!("{code:0width$b}", width = length as usize));
        };
        bits.push_str(&format!("{:08b}{:08b}{:08b}", 66, 0xc0, level));
        ue(&mut bits, 0); // seq_parameter_set_id
        ue(&mut bits, 0); // log2_max_frame_num_minus4
        ue(&mut bits, 2); // pic_order_cnt_type
        ue(&mut bits, 1); // max_num_ref_frames
        bits.push('0'); // gaps_in_frame_num_value_allowed_flag
        ue(&mut bits, width - 1); // pic_width_in_mbs_minus1
        ue(&mut bits, height - 1); // pic_height_in_map_units_minus1
        bits.push('1'); // frame_mbs_only_flag
        bits.push('1'); // direct_8x8_inference_flag
        bits.push('0'); // frame_cropping_flag
        bits.push('0'); // vui_parameters_present_flag
        bits.push('1'); // rbsp_stop_one_bit
        while !bits.len().is_multiple_of(8) {
            bits.push('0');
        }
        let mut unit = vec![0x67];
        unit.extend(
            bits.as_bytes()
                .chunks(8)
                .map(|byte| u8::from_str_radix(std::str::from_utf8(byte).unwrap(), 2).unwrap()),
        );
        unit
    }

    #[test]
    fn without_a_vui_the_depth_is_what_the_level_holds_of_the_picture() {
        // 1920 by 1088 is 120 by 68 macroblocks, 8160: level 4 holds 32768 of them, 4 pictures,
        // and level 3.1 18000, 2.
        assert_eq!(
            h264_reorder_depth(&baseline_without_vui(40, 120, 68)),
            Some(4)
        );
        assert_eq!(
            h264_reorder_depth(&baseline_without_vui(31, 120, 68)),
            Some(2)
        );
        // 64 by 48 is 12: level 3 holds 675 of them, 16 at most.
        assert_eq!(
            h264_reorder_depth(&baseline_without_vui(30, 4, 3)),
            Some(16)
        );
        // A level H.264 does not name is malformed.
        assert_eq!(h264_reorder_depth(&baseline_without_vui(7, 4, 3)), None);
    }

    #[test]
    fn emulation_prevention_bytes_are_taken_out() {
        let mut bits = Bits::of(&[0x67, 0, 0, 3, 1, 0xff], 1).unwrap();
        assert_eq!(bits.bits(24), Some(1));
        assert_eq!(bits.bits(8), Some(0xff));
        assert_eq!(bits.bit(), None);
    }
}
