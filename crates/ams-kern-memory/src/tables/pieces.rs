// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::Range;

use ams_kern_core::address::PAGE_SIZE;

use super::update::smaller_block_size;

/// A range that is handed out in aligned pieces, from a place in its middle to both
/// ends. All numbers are in pages.
#[derive(Clone, Debug)]
#[doc(alias = "AlignedMemoryBlock")]
pub(super) struct Pieces {
    before: Range<u64>,
    after: Range<u64>,
    alignment: u64,
}

const fn align_down(value: u64, alignment: u64) -> u64 {
    value - value % alignment
}

impl Pieces {
    /// `alignment` is the largest one that makes sense, in bytes.
    pub fn new(start: u64, num_pages: usize, alignment: usize) -> Self {
        let first = start / PAGE_SIZE as u64;
        let end = first + num_pages as u64;
        let mut pieces = Self {
            before: first..first,
            after: first..end,
            alignment: (alignment / PAGE_SIZE) as u64,
        };
        loop {
            let middle = first.next_multiple_of(pieces.alignment);
            if middle < align_down(end, pieces.alignment) {
                pieces.before.end = middle;
                pieces.after.start = middle;
                return pieces;
            }
            pieces.set_alignment(smaller_block_size(pieces.alignment()));
        }
    }

    pub fn alignment(&self) -> usize {
        self.alignment as usize * PAGE_SIZE
    }

    pub fn set_alignment(&mut self, alignment: usize) {
        debug_assert!(alignment <= self.alignment());
        self.alignment = (alignment / PAGE_SIZE) as u64;
    }

    /// Returns the address and the size of the next piece, unless what is left has
    /// a smaller alignment.
    #[doc(alias = "FindBlock")]
    pub fn take(&mut self, max_pages: Option<usize>) -> Option<(u64, usize)> {
        let limit = |available: u64| max_pages.map_or(available, |max| available.min(max as u64));
        let (first, count) = if self.after.end - self.after.start >= self.alignment {
            let available = align_down(self.after.end, self.alignment) - self.after.start;
            let count = limit(available);
            let first = self.after.start;
            self.after.start += count;
            (first, count)
        } else if self.before.end - self.before.start >= self.alignment {
            let first = self.before.start.next_multiple_of(self.alignment);
            let count = limit(self.before.end - first);
            self.before.end -= count;
            (self.before.end, count)
        } else {
            return None;
        };
        (count != 0).then_some((first * PAGE_SIZE as u64, count as usize))
    }
}

#[cfg(test)]
mod tests {
    use ams_util::{KIB, MIB};

    use super::*;

    #[test]
    fn large_pieces_come_first() {
        // From 1 MiB to 6 MiB and 64 KiB.
        let mut pieces = Pieces::new(MIB as u64, (5 * MIB + 64 * KIB) / PAGE_SIZE, 32 * MIB);
        assert_eq!(pieces.alignment(), 2 * MIB);
        let pages = |size| size / PAGE_SIZE;
        let first = pieces.take(Some(pages(2 * MIB)));
        assert_eq!(first, Some((2 * MIB as u64, pages(2 * MIB))));
        assert_eq!(pieces.take(None), Some((4 * MIB as u64, pages(2 * MIB))));
        assert_eq!(pieces.take(None), None);
        pieces.set_alignment(64 * KIB);
        assert_eq!(pieces.take(None), Some((6 * MIB as u64, 16)));
        assert_eq!(pieces.take(None), Some((MIB as u64, pages(MIB))));
        assert_eq!(pieces.take(None), None);
    }
}
