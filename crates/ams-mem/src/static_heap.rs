// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::fmt;
use core::mem::MaybeUninit;
use core::ptr::{self, NonNull};

use ams_lmem::ExpHeap;
use ams_os::{Mutex, MutexGuard, set_out_of_memory};

/// A heap of `SIZE` bytes that is part of the program.
///
/// ```
/// use ams_mem::StaticHeap;
///
/// #[cfg_attr(target_os = "horizon", global_allocator)]
/// static HEAP: StaticHeap<{ 16 * 1024 }> = StaticHeap::new();
/// # fn main() {}
/// ```
///
/// Only Horizon should use it for the whole program, because the simulated kernel allocates.
///
/// It is an [`ExpHeap`] behind a lock. Each allocation costs [`ExpHeap::BLOCK_OVERHEAD`] bytes. When
/// the memory is used up, allocations fail, and what Rust does then ends the program. The crash report
/// has the error 2003-0008.
#[doc(alias = "InitializeAllocator")]
pub struct StaticHeap<const SIZE: usize> {
    heap: Mutex<ExpHeap<'static>>,
    memory: UnsafeCell<Memory<SIZE>>,
}

#[repr(C, align(16))]
struct Memory<const SIZE: usize>([MaybeUninit<u8>; SIZE]);

// SAFETY: only the heap uses the memory, and it is behind a lock.
unsafe impl<const SIZE: usize> Sync for StaticHeap<SIZE> {}

impl<const SIZE: usize> StaticHeap<SIZE> {
    pub const fn new() -> Self {
        Self {
            heap: Mutex::new(ExpHeap::empty()),
            memory: UnsafeCell::new(Memory([MaybeUninit::uninit(); SIZE])),
        }
    }

    /// Returns the size of all free blocks together.
    pub fn total_free_size(&'static self) -> usize {
        self.lock().total_free_size()
    }

    /// Returns the size of the largest allocation that would succeed.
    pub fn allocatable_size(&'static self, align: usize) -> usize {
        self.lock().allocatable_size(align)
    }

    fn lock(&'static self) -> MutexGuard<'static, ExpHeap<'static>> {
        // SAFETY: the reference is to a static.
        unsafe { self.lock_static() }
    }

    /// # Safety
    ///
    /// The heap must live in a static.
    unsafe fn lock_static(&self) -> MutexGuard<'_, ExpHeap<'static>> {
        let mut heap = self.heap.lock();
        if heap.total_size() == 0 {
            // SAFETY: this happens once, so the reference is the only one. The caller upholds the
            // lifetime.
            let memory: &'static mut Memory<SIZE> = unsafe { &mut *self.memory.get() };
            heap.init(&mut memory.0);
        }
        heap
    }
}

impl<const SIZE: usize> Default for StaticHeap<SIZE> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const SIZE: usize> fmt::Debug for StaticHeap<SIZE> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaticHeap")
            .field("size", &SIZE)
            .finish_non_exhaustive()
    }
}

/// Returns the block as a global allocator does, and remembers a failure for the crash report.
pub(crate) fn into_raw(block: Option<NonNull<u8>>) -> *mut u8 {
    set_out_of_memory(block.is_none());
    block.map_or(ptr::null_mut(), NonNull::as_ptr)
}

// SAFETY: the blocks of the heap are aligned, do not overlap and stay until they are freed. A global
// allocator is always a static.
unsafe impl<const SIZE: usize> GlobalAlloc for StaticHeap<SIZE> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: see above.
        into_raw(unsafe { self.lock_static() }.allocate(layout))
    }

    unsafe fn dealloc(&self, block: *mut u8, _layout: Layout) {
        // SAFETY: see above.
        let mut heap = unsafe { self.lock_static() };
        if let Some(block) = NonNull::new(block) {
            // SAFETY: the caller promises that the block came from this heap.
            unsafe { heap.free(block) };
        }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let Some(old) = NonNull::new(block) else {
            return ptr::null_mut();
        };
        // SAFETY: see above.
        let mut heap = unsafe { self.lock_static() };
        // SAFETY: the caller promises that the block came from this heap.
        if unsafe { heap.resize(old, new_size) }.is_some() {
            return block;
        }
        let Ok(new_layout) = Layout::from_size_align(new_size, layout.align()) else {
            return ptr::null_mut();
        };
        let Some(new) = heap.allocate(new_layout) else {
            return into_raw(None);
        };
        // SAFETY: both blocks have at least that size, and they do not overlap.
        unsafe { new.copy_from_nonoverlapping(old, layout.size().min(new_size)) };
        // SAFETY: as above. The content has moved.
        unsafe { heap.free(old) };
        new.as_ptr()
    }
}

/// The allocator of a program that never allocates. Every allocation fails.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoHeap;

// SAFETY: it never returns memory.
unsafe impl GlobalAlloc for NoHeap {
    unsafe fn alloc(&self, _layout: Layout) -> *mut u8 {
        into_raw(None)
    }

    unsafe fn dealloc(&self, _block: *mut u8, _layout: Layout) {}
}
