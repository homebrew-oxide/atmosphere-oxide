// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory for the objects of a session. It is two blocks that only grow, so that all of it can
//! be reclaimed at once.

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::Cell;

const BLOCK_COUNT: usize = 2;

/// Memory that is left for everything but the objects.
const RESERVED_SIZE: usize = 30 * 1024 * 1024;

/// The size of each block for a process that uses this much memory.
pub const fn heap_block_size(used_memory: usize) -> usize {
    used_memory.saturating_sub(RESERVED_SIZE) / BLOCK_COUNT
}

/// How full the heap is, in bytes. Both are zero while no session is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapUsage {
    pub used: usize,
    pub total: usize,
}

#[derive(Default)]
pub(crate) struct Heap {
    blocks: [Vec<u8>; BLOCK_COUNT],
    block_size: usize,
    current: usize,
    usage: Rc<Cell<HeapUsage>>,
}

impl Heap {
    pub fn usage(&self) -> Rc<Cell<HeapUsage>> {
        self.usage.clone()
    }

    fn publish(&self) {
        self.usage.set(HeapUsage {
            used: self.block_size * self.current + self.blocks[self.current].len(),
            total: self.block_size * BLOCK_COUNT,
        });
    }

    pub fn initialize(&mut self, block_size: usize) {
        self.block_size = block_size;
        self.current = 0;
        self.blocks = core::array::from_fn(|_| Vec::with_capacity(block_size));
        self.publish();
    }

    pub fn finalize(&mut self) {
        self.block_size = 0;
        self.current = 0;
        self.blocks = Default::default();
        self.publish();
    }

    /// Returns the position of zeroed memory, which is a multiple of 8.
    pub fn allocate(&mut self, size: usize) -> Option<u32> {
        let size = size.checked_next_multiple_of(8)?;
        if size > self.block_size {
            return None;
        }
        if self.blocks[self.current].len() + size > self.block_size {
            if self.current == BLOCK_COUNT - 1 {
                return None;
            }
            self.current += 1;
        }
        let block = &mut self.blocks[self.current];
        let position = self.block_size * self.current + block.len();
        block.resize(block.len() + size, 0);
        self.publish();
        u32::try_from(position).ok()
    }

    /// Only the last allocation gives its memory back.
    pub fn deallocate(&mut self, position: u32, size: usize) {
        let size = size.next_multiple_of(8);
        let start = self.block_size * self.current;
        let block = &mut self.blocks[self.current];
        if position as usize + size == start + block.len() {
            block.truncate(block.len() - size);
            self.publish();
        }
    }

    pub fn bytes(&self, position: u32, length: usize) -> &[u8] {
        let position = position as usize;
        &self.blocks[position / self.block_size][position % self.block_size..][..length]
    }

    pub fn bytes_mut(&mut self, position: u32, length: usize) -> &mut [u8] {
        let position = position as usize;
        &mut self.blocks[position / self.block_size][position % self.block_size..][..length]
    }

    pub fn u32(&self, position: u32) -> u32 {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(self.bytes(position, 4));
        u32::from_le_bytes(bytes)
    }

    pub fn set_u32(&mut self, position: u32, value: u32) {
        self.bytes_mut(position, 4)
            .copy_from_slice(&value.to_le_bytes());
    }
}
