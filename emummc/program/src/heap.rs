// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! The missing heap.

use core::alloc::{GlobalAlloc, Layout};
use core::ptr;

/// Has no memory.
///
/// This program never allocates. But dependencies link the `alloc` crate when
/// another program of the same build needs that, and then there has to be an
/// allocator.
struct NoHeap;

// SAFETY: Null is the answer if there is no memory, so nothing can be freed.
unsafe impl GlobalAlloc for NoHeap {
    unsafe fn alloc(&self, _: Layout) -> *mut u8 {
        ptr::null_mut()
    }

    unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
}

#[global_allocator]
static HEAP: NoHeap = NoHeap;
