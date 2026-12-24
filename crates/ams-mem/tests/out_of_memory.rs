// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The reason that the crash report has when an allocation ends the program. It belongs to the whole
//! program, so this is the only test here.

use std::alloc::{GlobalAlloc, Layout};

use ams_mem::{NoHeap, StandardAllocator, StaticHeap, StaticMemory};
use ams_os::abort_result;

const OUT_OF_MEMORY: Option<&str> = Some("2003-0008");

fn reason() -> Option<String> {
    abort_result().map(|error| error.to_string())
}

#[test]
fn tells_that_the_last_allocation_failed() {
    static SMALL: StaticHeap<0x400> = StaticHeap::new();
    static LARGE: StandardAllocator = StandardAllocator::new();
    static MEMORY: StaticMemory<0x10000> = StaticMemory::new();

    LARGE.initialize(MEMORY.take());
    let heaps: [&dyn GlobalAlloc; 2] = [&SMALL, &LARGE];
    let fits = Layout::new::<[u64; 4]>();
    let too_large = Layout::new::<[u8; 0x20000]>();
    assert_eq!(reason(), None);
    for heap in heaps {
        // SAFETY: The layout is not empty.
        assert!(unsafe { heap.alloc(too_large) }.is_null());
        assert_eq!(reason().as_deref(), OUT_OF_MEMORY);
        // SAFETY: As above.
        let block = unsafe { heap.alloc(fits) };
        assert_eq!(reason(), None);
        // SAFETY: The block is from this heap and has this layout.
        assert!(unsafe { heap.realloc(block, fits, too_large.size()) }.is_null());
        assert_eq!(reason().as_deref(), OUT_OF_MEMORY);
        // SAFETY: As above, and `realloc` left the block as it was.
        unsafe { heap.dealloc(block, fits) };
        // SAFETY: The layout is not empty.
        assert!(!unsafe { heap.alloc(fits) }.is_null());
        assert_eq!(reason(), None);
    }
    // SAFETY: The layout is not empty.
    assert!(unsafe { NoHeap.alloc(fits) }.is_null());
    assert_eq!(reason().as_deref(), OUT_OF_MEMORY);
}
