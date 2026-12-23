// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Tests of the heap inside of the program.

use std::alloc::{GlobalAlloc, Layout};

use ams_mem::StaticHeap;
use ams_svc_user::simulation;

/// Wraps the calls, so that each one has its own reason to be fine.
struct Block {
    address: *mut u8,
    layout: Layout,
}

static HEAP: StaticHeap<0x1000> = StaticHeap::new();

impl Block {
    fn new(size: usize, align: usize) -> Option<Self> {
        let layout = Layout::from_size_align(size, align).unwrap();
        // SAFETY: the size is not zero.
        let address = unsafe { HEAP.alloc(layout) };
        assert!(address.addr().is_multiple_of(align));
        (!address.is_null()).then_some(Self { address, layout })
    }

    fn resize(&mut self, size: usize) {
        // SAFETY: the block is in use and has this layout.
        self.address = unsafe { HEAP.realloc(self.address, self.layout, size) };
        self.layout = Layout::from_size_align(size, self.layout.align()).unwrap();
        assert!(self.address.addr().is_multiple_of(self.layout.align()));
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: the block has this size, and the tests only read what they wrote.
        unsafe { std::slice::from_raw_parts_mut(self.address, self.layout.size()) }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: the block is in use and has this layout.
        unsafe { HEAP.dealloc(self.address, self.layout) };
    }
}

#[test]
fn blocks_keep_their_content_when_they_change_their_size() {
    simulation::run(|| {
        let free = HEAP.total_free_size();
        let mut first = Block::new(0x40, 0x40).unwrap();
        first.bytes().fill(0x5A);
        let mut second = Block::new(0x40, 0x40).unwrap();
        second.bytes().fill(0xA5);

        let before = first.address;
        first.resize(0x200);
        assert_ne!(first.address, before);
        assert_eq!(first.bytes()[..0x40], [0x5A; 0x40]);

        let before = first.address;
        first.resize(0x40);
        assert_eq!(first.address, before);
        assert_eq!(second.bytes(), [0xA5; 0x40]);
        assert!(Block::new(0x2000, 8).is_none());

        drop((first, second));
        assert_eq!(HEAP.total_free_size(), free);
    });
}
