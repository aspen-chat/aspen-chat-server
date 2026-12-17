// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::atoms::limits::*;
use crate::atoms::{Atom, AtomHeader, AtomIterator, ReadAtom, Result, decode_error};

// Aspen fork: the composition time atom is read, so a sample's presentation time is its decode
// time and its offset, where 0.6.1 leaves it unread and stamps a packet with its decode time,
// which puts the pictures of video with B-frames out of order.

/// Composition time atom: each run of samples, and the offset from their decode times to their
/// presentation times.
#[derive(Debug)]
pub struct CttsAtom {
    /// The first sample of each run, in order, for finding a sample's run by binary search.
    first_samples: Vec<u32>,
    offsets: Vec<i32>,
    /// The sample after the table's last.
    end: u32,
}

impl CttsAtom {
    /// The offset from the decode time of the sample `sample_num` (from 0) to its presentation
    /// time, in the media's timescale; 0 past the table's end.
    pub fn offset_for_sample(&self, sample_num: u32) -> i64 {
        if sample_num >= self.end {
            return 0;
        }
        let run = self.first_samples.partition_point(|first| *first <= sample_num);
        match run.checked_sub(1) {
            Some(run) => i64::from(self.offsets[run]),
            None => 0,
        }
    }
}

impl Atom for CttsAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (version, _) = it.read_extended_header()?;

        if version > 1 {
            return decode_error("isomp4 (ctts): invalid ctts version");
        }

        let entry_count = it.read_u32()?;

        // Limit the maximum initial capacity to prevent malicious files from using all the
        // available memory.
        let capacity = MAX_TABLE_INITIAL_CAPACITY.min(entry_count as usize);
        let mut first_samples = Vec::with_capacity(capacity);
        let mut offsets = Vec::with_capacity(capacity);
        let mut next_sample: u32 = 0;

        for _ in 0..entry_count {
            let sample_count = it.read_u32()?;
            // Version 0 offsets are unsigned by the letter of the specification, but writers put
            // negative offsets in them too; read as signed, as every player does.
            let offset = it.read_i32()?;
            first_samples.push(next_sample);
            offsets.push(offset);
            let Some(next) = next_sample.checked_add(sample_count) else {
                return decode_error("isomp4 (ctts): sample count overflow");
            };
            next_sample = next;
        }

        Ok(CttsAtom { first_samples, offsets, end: next_sample })
    }
}

// Aspen fork: the fork's own tests.
#[cfg(test)]
mod tests {
    use super::CttsAtom;

    #[test]
    fn each_sample_takes_its_runs_offset() {
        // Two samples at +1024, one at -512, three at 0.
        let ctts = CttsAtom { first_samples: vec![0, 2, 3], offsets: vec![1024, -512, 0], end: 6 };
        let offsets: Vec<i64> = (0..8).map(|sample| ctts.offset_for_sample(sample)).collect();
        assert_eq!(offsets, [1024, 1024, -512, 0, 0, 0, 0, 0]);
        let past = CttsAtom { first_samples: vec![0], offsets: vec![512], end: 2 };
        assert_eq!(past.offset_for_sample(1), 512);
        assert_eq!(past.offset_for_sample(2), 0);
    }
}
