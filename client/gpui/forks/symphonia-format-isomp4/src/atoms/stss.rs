// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::atoms::limits::*;
use crate::atoms::{Atom, AtomHeader, AtomIterator, ReadAtom, Result};

// Aspen fork: the sync sample atom is read, so a seek lands on a sample a decoder can start
// from, where 0.6.1 leaves it unread and lands a video track's seek on any sample.

/// Sync sample atom: the samples a decoder can start from. A track without one starts from any.
#[derive(Debug)]
pub struct StssAtom {
    /// The sync samples' numbers, from 0, in order.
    sync_samples: Vec<u32>,
}

impl StssAtom {
    /// The last sync sample at or before `sample_num` (from 0), or the first sample where none is.
    pub fn sync_sample_at_or_before(&self, sample_num: u32) -> u32 {
        let after = self.sync_samples.partition_point(|sync| *sync <= sample_num);
        match after.checked_sub(1) {
            Some(index) => self.sync_samples[index],
            None => 0,
        }
    }
}

impl Atom for StssAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (_, _) = it.read_extended_header()?;

        let entry_count = it.read_u32()?;

        // Limit the maximum initial capacity to prevent malicious files from using all the
        // available memory.
        let mut sync_samples =
            Vec::with_capacity(MAX_TABLE_INITIAL_CAPACITY.min(entry_count as usize));

        for _ in 0..entry_count {
            // The table numbers samples from 1.
            sync_samples.push(it.read_u32()?.saturating_sub(1));
        }

        // A table out of order is put in order rather than refused.
        sync_samples.sort_unstable();

        Ok(StssAtom { sync_samples })
    }
}

// Aspen fork: the fork's own tests.
#[cfg(test)]
mod tests {
    use super::StssAtom;

    #[test]
    fn a_seek_lands_on_the_last_sync_sample_before_it() {
        let stss = StssAtom { sync_samples: vec![0, 30, 60] };
        assert_eq!(stss.sync_sample_at_or_before(0), 0);
        assert_eq!(stss.sync_sample_at_or_before(29), 0);
        assert_eq!(stss.sync_sample_at_or_before(30), 30);
        assert_eq!(stss.sync_sample_at_or_before(45), 30);
        assert_eq!(stss.sync_sample_at_or_before(1000), 60);
        let late = StssAtom { sync_samples: vec![5] };
        assert_eq!(late.sync_sample_at_or_before(2), 0);
    }
}
