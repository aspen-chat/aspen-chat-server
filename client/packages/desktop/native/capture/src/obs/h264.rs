//! What the output changes in the encoders' H.264 before it is sent.

/// H.264's `profile_idc` for the baseline profile.
const BASELINE: u8 = 66;
/// `constraint_set0_flag` and `constraint_set1_flag`: a baseline stream that keeps to the main
/// profile's subset too, which is constrained baseline.
const CONSTRAINED: u8 = 0xc0;
const SPS: u8 = 7;

/// Marks every baseline SPS in Annex B `data` as constrained baseline, and says whether `data`
/// holds an SPS at all. Constrained baseline is baseline without flexible macroblock ordering,
/// arbitrary slice order, or redundant slices, none of which any encoder libobs has uses, so
/// their baseline streams are all constrained baseline, which the capture connection offers
/// (`42e01f`); VideoToolbox, the one that does not say so, has no profile that would. Setting the
/// flags cannot change the NAL unit's emulation prevention: the byte follows `profile_idc` (66)
/// and precedes `level_idc`, neither of which is zero.
pub(super) fn constrain_baseline(data: &mut [u8]) -> bool {
    let mut held = false;
    for at in 0..data.len().saturating_sub(5) {
        if data[at..at + 3] == [0, 0, 1] && data[at + 3] & 0x1f == SPS {
            held = true;
            if data[at + 4] == BASELINE {
                data[at + 5] |= CONSTRAINED;
            }
        }
    }
    held
}

#[cfg(test)]
mod tests {
    use super::constrain_baseline;

    #[test]
    fn a_baseline_sps_is_marked_constrained_and_others_are_left_alone() {
        // An SPS of baseline at level 3.1 with no constraint flags, its PPS, and a slice.
        let mut keyframe = vec![0, 0, 0, 1, 0x67, 66, 0x00, 31, 0xac];
        keyframe.extend([0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
        keyframe.extend([0, 0, 1, 0x65, 0x88, 0x84]);
        assert!(constrain_baseline(&mut keyframe));
        assert_eq!(keyframe[..9], [0, 0, 0, 1, 0x67, 66, 0xc0, 31, 0xac]);
        assert_eq!(
            keyframe[9..],
            [
                0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 1, 0x65, 0x88, 0x84
            ]
        );

        let mut high = vec![0, 0, 1, 0x67, 100, 0x00, 40, 0xac];
        assert!(constrain_baseline(&mut high));
        assert_eq!(high, [0, 0, 1, 0x67, 100, 0x00, 40, 0xac]);
    }

    #[test]
    fn a_frame_without_an_sps_says_so_and_is_unchanged() {
        let mut slice = vec![0, 0, 1, 0x41, 0x9a, 0x02, 0x04, 0x00];
        assert!(!constrain_baseline(&mut slice));
        assert_eq!(slice, [0, 0, 1, 0x41, 0x9a, 0x02, 0x04, 0x00]);
        assert!(!constrain_baseline(&mut []));
    }
}
