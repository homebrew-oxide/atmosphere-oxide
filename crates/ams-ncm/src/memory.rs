// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::alloc::{AllocError, Allocator, Layout};
use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};

use ams_mem::StandardAllocator;

use crate::MemoryResourceState;

/// Counts what a heap allocates.
#[derive(Debug, Default)]
pub struct HeapState {
    allocated: AtomicUsize,
    peak_allocated: AtomicUsize,
    largest: AtomicUsize,
}

impl HeapState {
    pub const fn new() -> Self {
        Self {
            allocated: AtomicUsize::new(0),
            peak_allocated: AtomicUsize::new(0),
            largest: AtomicUsize::new(0),
        }
    }

    pub fn allocate(&self, size: usize) {
        self.request(size);
        self.add(size);
    }

    fn request(&self, size: usize) {
        self.largest.fetch_max(size, Ordering::Relaxed);
    }

    fn add(&self, size: usize) {
        let allocated = self.allocated.fetch_add(size, Ordering::Relaxed) + size;
        self.peak_allocated.fetch_max(allocated, Ordering::Relaxed);
    }

    pub fn free(&self, size: usize) {
        self.allocated.fetch_sub(size, Ordering::Relaxed);
    }

    /// Combines the counters with what the heap itself knows.
    #[doc(alias = "GetMemoryResourceState")]
    pub fn report(&self, allocatable_size: usize, total_free_size: usize) -> MemoryResourceState {
        MemoryResourceState {
            peak_total_allocated_size: self.peak_allocated.load(Ordering::Relaxed) as u64,
            peak_allocated_size: self.largest.load(Ordering::Relaxed) as u64,
            allocatable_size: allocatable_size as u64,
            total_free_size: total_free_size as u64,
        }
    }
}

/// The memory for the databases of some storages. With a heap of their own, they cannot take the
/// memory of the others.
#[doc(alias = "ContentMetaMemoryResource")]
#[derive(Debug, Default)]
pub struct ContentMetaHeap {
    heap: StandardAllocator,
    state: HeapState,
}

impl ContentMetaHeap {
    /// Creates a heap without memory. All allocations fail.
    pub const fn new() -> Self {
        Self {
            heap: StandardAllocator::new(),
            state: HeapState::new(),
        }
    }

    /// Gives the heap its memory.
    ///
    /// # Panics
    ///
    /// Panics if the heap has memory already, or if the memory is too small.
    pub fn initialize(&self, memory: &'static mut [u8]) {
        self.heap.initialize(memory);
    }

    pub fn state(&self) -> MemoryResourceState {
        self.state
            .report(self.heap.allocatable_size(), self.heap.total_free_size())
    }

    fn block_size(&self, block: NonNull<u8>) -> usize {
        self.heap.size_of(block.as_ptr()).unwrap_or(0)
    }
}

// SAFETY: The blocks of the heap are aligned, do not overlap and stay until they are freed. The heap
// itself does not move, because this is a reference.
#[allow(unsafe_code)]
unsafe impl Allocator for &ContentMetaHeap {
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        self.state.request(layout.size());
        let block = self.heap.allocate(layout).ok_or(AllocError)?;
        self.state.add(self.block_size(block));
        Ok(NonNull::slice_from_raw_parts(block, layout.size()))
    }

    unsafe fn deallocate(&self, block: NonNull<u8>, _layout: Layout) {
        self.state.free(self.block_size(block));
        // SAFETY: The caller does not use the block any more.
        unsafe { self.heap.free(block) };
    }
}
