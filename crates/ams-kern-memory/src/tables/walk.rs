// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_core::address::{PhysicalAddress, ProcessAddress};
use ams_kern_core::page_table::{Block, Cursor, PageTable};

use super::update::Entries;

/// Physical memory without a gap, or a gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Run {
    pub start: Option<PhysicalAddress>,
    pub size: usize,
}

impl Run {
    fn new(block: &Block) -> Self {
        // The block can start before the address that was searched.
        let offset = block.address.map_or(0, |start| start.offset_in(block.size));
        Self {
            start: block.address,
            size: block.size - offset,
        }
    }

    /// Removes a part from the start.
    pub fn skip(&mut self, size: usize) {
        self.start = self.start.map(|start| start + size);
        self.size -= size;
    }

    fn is_continued_by(&self, start: Option<PhysicalAddress>) -> bool {
        self.start.map(|own| own + self.size) == start
    }
}

/// The physical memory behind a range of virtual addresses, in the largest possible
/// parts. The page table must be locked.
#[derive(Debug)]
pub(super) struct Runs<'a> {
    table: &'a PageTable,
    entries: Entries,
    cursor: Cursor,
    next: Run,
    remaining: usize,
}

impl<'a> Runs<'a> {
    /// # Panics
    ///
    /// Panics if the range is not in the table.
    pub fn new(
        table: &'a PageTable,
        entries: Entries,
        address: ProcessAddress,
        size: usize,
    ) -> Self {
        let (cursor, block) = table
            .find(&entries, address)
            .expect("the range is in the table");
        let next = match block.address {
            Some(_) => Run::new(&block),
            None => Run {
                start: None,
                size: block.size - address.offset_in(block.size),
            },
        };
        Self {
            table,
            entries,
            cursor,
            next,
            remaining: size,
        }
    }
}

impl Iterator for Runs<'_> {
    type Item = Run;

    fn next(&mut self) -> Option<Run> {
        if self.remaining == 0 {
            return None;
        }
        let mut run = self.next;
        while run.size < self.remaining {
            let block = self
                .table
                .advance(&self.entries, &mut self.cursor)
                .expect("the range is in the table");
            if !run.is_continued_by(block.address) {
                self.next = Run::new(&block);
                break;
            }
            run.size += block.size;
        }
        run.size = run.size.min(self.remaining);
        self.remaining -= run.size;
        Some(run)
    }
}
