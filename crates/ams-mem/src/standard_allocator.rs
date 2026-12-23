// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::alloc::{GlobalAlloc, Layout};
use core::fmt;
use core::mem::MaybeUninit;
use core::ptr::{self, NonNull};

use ams_os::Mutex;

use crate::page_table::{MIN_ALIGN, PAGE_SIZE, Page, PageTable, Statistics};

/// A heap for programs that allocate a lot.
///
/// Blocks of up to 2720 bytes share pages with blocks of a similar size, and larger ones get pages of
/// their own. That makes allocations fast and keeps the memory in one piece. A
/// [`StaticHeap`](crate::StaticHeap) needs less memory if there are few blocks.
///
/// The heap has no memory until [`Self::initialize`]. It then takes 48 bytes of each page, plus up to
/// two pages at the ends, for its own data. Blocks have no overhead except for the rounding of their
/// size. The value itself has about 1300 bytes.
///
/// ```
/// use ams_mem::{StandardAllocator, StaticMemory};
///
/// #[cfg_attr(target_os = "horizon", global_allocator)]
/// static HEAP: StandardAllocator = StandardAllocator::new();
/// static MEMORY: StaticMemory<{ 64 * 1024 }> = StaticMemory::new();
///
/// // At the start of the program:
/// HEAP.initialize(MEMORY.take());
/// ```
#[derive(Debug)]
pub struct StandardAllocator(Mutex<Heap>);

struct Heap {
    /// The first page of the table.
    start: NonNull<u8>,
    table: PageTable<'static>,
}

// SAFETY: The heap owns its memory, which is not tied to a thread.
unsafe impl Send for Heap {}

#[repr(C, align(0x1000))]
struct RawPage([MaybeUninit<u8>; PAGE_SIZE]);

impl Heap {
    /// Divides memory into the table and the pages that it describes.
    fn new(memory: &'static mut [u8]) -> Self {
        // SAFETY: Bytes are always valid as uninitialized ones, and nobody gets them back.
        let (_, pages, _) = unsafe { memory.align_to_mut::<RawPage>() };
        let table_size = (pages.len() * size_of::<Page>()).div_ceil(PAGE_SIZE);
        let (table, pages) = pages.split_at_mut(table_size);
        let table = table.as_mut_ptr().cast::<MaybeUninit<Page>>();
        // SAFETY: These pages have room for all entries, and nothing else uses them.
        let table = unsafe { core::slice::from_raw_parts_mut(table, pages.len()) };
        table.fill(MaybeUninit::new(Page::EMPTY));
        // SAFETY: All elements were just set.
        let table = unsafe { table.assume_init_mut() };
        let start = NonNull::from(pages).cast::<u8>();
        Self {
            start,
            table: PageTable::new(table, start.addr().get()),
        }
    }

    fn block(&self, offset: usize) -> NonNull<u8> {
        // SAFETY: The table only knows offsets inside of the pages.
        unsafe { self.start.add(offset) }
    }

    /// Returns the offset of an address, which is invalid if the address is not in the heap.
    fn offset(&self, block: *const u8) -> usize {
        block.addr().wrapping_sub(self.start.addr().get())
    }

    fn allocate(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        let align = layout.align().max(MIN_ALIGN);
        let offset = self.table.allocate(layout.size(), align)?;
        Some(self.block(offset))
    }

    #[track_caller]
    fn free(&mut self, block: NonNull<u8>) {
        let offset = self.offset(block.as_ptr());
        assert!(
            self.table.free(offset),
            "{block:p} is not a block of this heap"
        );
    }

    /// # Safety
    ///
    /// The block must be in use, and if the result is a block, the old one must not be used any more.
    unsafe fn reallocate(&mut self, block: NonNull<u8>, layout: Layout) -> Option<NonNull<u8>> {
        let offset = self.offset(block.as_ptr());
        let old_size = self.table.size(offset)?;
        let is_aligned = block.addr().get().is_multiple_of(layout.align());
        if is_aligned && self.table.resize(offset, layout.size(), false) {
            return Some(block);
        }
        let Some(new) = self.allocate(layout) else {
            // The block may still be good enough where it is.
            let stays = is_aligned && self.table.resize(offset, layout.size(), true);
            return stays.then_some(block);
        };
        // SAFETY: Both blocks have at least that size, and they do not overlap.
        unsafe { new.copy_from_nonoverlapping(block, old_size.min(layout.size())) };
        self.free(block);
        Some(new)
    }
}

impl StandardAllocator {
    /// The least memory that [`Self::initialize`] takes.
    #[doc(alias = "MinimumAllocatorSize")]
    pub const MIN_SIZE: usize = 4 * PAGE_SIZE;

    /// Creates a heap without memory. All allocations fail.
    pub const fn new() -> Self {
        Self(Mutex::new(Heap {
            start: NonNull::dangling(),
            table: PageTable::<'static>::empty(),
        }))
    }

    /// Gives the heap its memory.
    ///
    /// # Panics
    ///
    /// Panics if the heap has memory already, or if there are less than [`Self::MIN_SIZE`] bytes.
    #[doc(alias = "Initialize")]
    pub fn initialize(&self, memory: &'static mut [u8]) {
        assert!(
            memory.len() >= Self::MIN_SIZE,
            "not enough memory for a heap"
        );
        let mut heap = self.0.lock();
        assert!(heap.table.is_empty(), "the heap has memory already");
        *heap = Heap::new(memory);
    }

    /// Allocates a block, or returns nothing if there is no room.
    ///
    /// A size of zero is the same as one. Every block is aligned to 16 bytes at least.
    #[doc(alias = "Allocate")]
    pub fn allocate(&self, layout: Layout) -> Option<NonNull<u8>> {
        self.0.lock().allocate(layout)
    }

    /// Frees a block.
    ///
    /// # Panics
    ///
    /// Panics if there is no block at that address.
    ///
    /// # Safety
    ///
    /// The block must not be used any more.
    #[doc(alias = "Free")]
    pub unsafe fn free(&self, block: NonNull<u8>) {
        self.0.lock().free(block);
    }

    /// Changes the size or the alignment of a block, which can move it. If there is no room, the
    /// result is nothing and the block stays as it was.
    ///
    /// # Safety
    ///
    /// The block must be from this heap and in use. If the result is a block, the old one must not be
    /// used any more.
    #[doc(alias = "Reallocate")]
    pub unsafe fn reallocate(&self, block: NonNull<u8>, layout: Layout) -> Option<NonNull<u8>> {
        // SAFETY: The caller upholds the contract.
        unsafe { self.0.lock().reallocate(block, layout) }
    }

    /// Makes a block smaller where it is, and returns its new size. Only whole pages become free.
    ///
    /// # Panics
    ///
    /// Panics if there is no block at that address, or if it is smaller than `size`.
    ///
    /// # Safety
    ///
    /// Nothing may use the block beyond the new size any more.
    #[doc(alias = "Shrink")]
    pub unsafe fn shrink(&self, block: NonNull<u8>, size: usize) -> usize {
        let mut heap = self.0.lock();
        let offset = heap.offset(block.as_ptr());
        let old_size = heap.table.size(offset);
        let new_size = old_size.filter(|old_size| size <= *old_size).and_then(|_| {
            let is_resized = heap.table.resize(offset, size, true);
            is_resized.then(|| heap.table.size(offset))?
        });
        new_size.expect("only blocks of this heap can shrink")
    }

    /// Returns the size of a block, which can be more than what was asked for, or nothing if there is
    /// no block at that address.
    #[doc(alias = "GetSizeOf")]
    pub fn size_of(&self, block: *const u8) -> Option<usize> {
        let heap = self.0.lock();
        heap.table.size(heap.offset(block))
    }

    /// Returns the size of all free parts together.
    #[doc(alias = "GetTotalFreeSize")]
    pub fn total_free_size(&self) -> usize {
        self.statistics().total_free_size
    }

    /// Returns the size of the largest block that needs pages of its own and would still fit. Smaller
    /// blocks may fit even if this is zero.
    #[doc(alias = "GetAllocatableSize")]
    pub fn allocatable_size(&self) -> usize {
        self.statistics().largest_free_size
    }

    fn statistics(&self) -> Statistics {
        self.0.lock().table.statistics()
    }

    /// Calls `f` with every block and its size. It must not use the heap.
    #[doc(alias = "WalkAllocatedBlocks")]
    pub fn for_each_block(&self, mut f: impl FnMut(NonNull<u8>, usize)) {
        let heap = self.0.lock();
        heap.table
            .for_each_block(|offset, size| f(heap.block(offset), size));
    }
}

impl Default for StandardAllocator {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Heap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Heap")
            .field("start", &self.start)
            .field("statistics", &self.table.statistics())
            .finish()
    }
}

fn into_raw(block: Option<NonNull<u8>>) -> *mut u8 {
    block.map_or(ptr::null_mut(), NonNull::as_ptr)
}

// SAFETY: The blocks of the heap are aligned, do not overlap and stay until they are freed.
unsafe impl GlobalAlloc for StandardAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        into_raw(self.allocate(layout))
    }

    unsafe fn dealloc(&self, block: *mut u8, _layout: Layout) {
        if let Some(block) = NonNull::new(block) {
            // SAFETY: The caller does not use the block any more.
            unsafe { self.free(block) };
        }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_layout = Layout::from_size_align(new_size, layout.align());
        let new = NonNull::new(block)
            .zip(new_layout.ok())
            .and_then(|(block, layout)| {
                // SAFETY: The caller upholds the contract.
                unsafe { self.reallocate(block, layout) }
            });
        into_raw(new)
    }
}
