// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::alloc::{GlobalAlloc, Layout};

use ams_mem::StaticHeap;
use ams_ncm::{HeapState, MemoryResourceState};

/// The memory for everything but the databases.
#[global_allocator]
static HEAP: CountedHeap = CountedHeap {
    heap: StaticHeap::new(),
    state: HeapState::new(),
};

struct CountedHeap {
    heap: StaticHeap<0x10_0000>,
    state: HeapState,
}

// SAFETY: The blocks come from another allocator, which gets the same arguments.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountedHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.state.allocate(layout.size());
        // SAFETY: See above.
        unsafe { self.heap.alloc(layout) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        self.state.free(layout.size());
        // SAFETY: See above.
        unsafe { self.heap.dealloc(block, layout) }
    }
}

pub fn state() -> MemoryResourceState {
    HEAP.state
        .report(HEAP.heap.allocatable_size(4), HEAP.heap.total_free_size())
}
