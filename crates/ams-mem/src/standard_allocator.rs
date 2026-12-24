// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::alloc::{AllocError, Allocator, GlobalAlloc, Layout};
use core::fmt;
use core::mem::MaybeUninit;
use core::ptr::{self, NonNull};
use core::sync::atomic::AtomicU8;

use ams_crypto::{Digest, Sha1};
use ams_os::{Mutex, MutexGuard};

use crate::page_table::{MIN_ALIGN, PAGE_SIZE, Page, PageTable, Statistics};
use crate::thread_cache::Caches;

/// A heap for programs that allocate a lot.
///
/// Blocks of up to 2720 bytes share pages with blocks of a similar size, and larger ones get pages of
/// their own. That makes allocations fast and keeps the memory in one piece. A
/// [`StaticHeap`](crate::StaticHeap) needs less memory if there are few blocks.
///
/// The heap has no memory until [`Self::initialize`]. It then takes 49 bytes of each page, plus up to
/// two pages at the ends, for its own data. Blocks have no overhead except for the rounding of their
/// size. The value itself has about 1400 bytes.
///
/// It is also an [`Allocator`], so collections can use it even if the program has another global
/// allocator, for example with `Vec::new_in(&HEAP)`.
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
pub struct StandardAllocator {
    heap: Mutex<Heap>,
    caches: Caches,
}

/// The part that all threads share.
#[doc(alias = "CentralHeap")]
pub struct Heap {
    /// The first page of the table.
    start: NonNull<u8>,
    table: PageTable<'static>,
    /// All of the memory, also the part for the table.
    memory: *mut [MaybeUninit<u8>],
}

// SAFETY: The heap owns its memory, which is not tied to a thread.
unsafe impl Send for Heap {}

#[repr(C, align(0x1000))]
struct RawPage([MaybeUninit<u8>; PAGE_SIZE]);

impl Heap {
    /// Divides memory into the table and the pages that it describes.
    fn new(memory: &'static mut [u8]) -> Self {
        const ENTRY_SIZE: usize = size_of::<Page>() + size_of::<AtomicU8>();

        let memory = ptr::from_mut(memory) as *mut [MaybeUninit<u8>];
        // SAFETY: Bytes are always valid as uninitialized ones, and nobody gets the old reference
        // back.
        let bytes: &'static mut [MaybeUninit<u8>] = unsafe { &mut *memory };
        // SAFETY: Uninitialized memory can have any type that is made of it.
        let (_, pages, _) = unsafe { bytes.align_to_mut::<RawPage>() };
        let table_size = (pages.len() * ENTRY_SIZE).div_ceil(PAGE_SIZE);
        let (table, pages) = pages.split_at_mut(table_size);
        let table = table.as_mut_ptr().cast::<MaybeUninit<Page>>();
        let page_classes = table
            .wrapping_add(pages.len())
            .cast::<MaybeUninit<AtomicU8>>();
        // SAFETY: These pages have room for all entries, and nothing else uses them.
        let table = unsafe { core::slice::from_raw_parts_mut(table, pages.len()) };
        // SAFETY: As above. The classes come after the other entries.
        let page_classes = unsafe { core::slice::from_raw_parts_mut(page_classes, pages.len()) };
        table.fill(MaybeUninit::new(Page::EMPTY));
        page_classes.fill_with(|| MaybeUninit::new(AtomicU8::new(0)));
        // SAFETY: All elements were just set.
        let table = unsafe { table.assume_init_mut() };
        // SAFETY: As above.
        let page_classes = unsafe { page_classes.assume_init_ref() };
        let start = NonNull::from(pages).cast::<u8>();
        Self {
            start,
            table: PageTable::new(table, page_classes, start.addr().get()),
            memory,
        }
    }

    const fn empty() -> Self {
        Self {
            start: NonNull::dangling(),
            table: PageTable::<'static>::empty(),
            memory: ptr::slice_from_raw_parts_mut(ptr::null_mut(), 0),
        }
    }

    /// Returns the first page and the classes of all pages, as [`PageTable`] stores them.
    pub fn parts(&self) -> (NonNull<u8>, &'static [AtomicU8]) {
        (self.start, self.table.page_classes())
    }

    fn block(&self, offset: usize) -> NonNull<u8> {
        // SAFETY: The table only knows offsets inside of the pages.
        unsafe { self.start.add(offset) }
    }

    /// Returns the offset of an address, which is invalid if the address is not in the heap.
    fn offset(&self, block: *const u8) -> usize {
        block.addr().wrapping_sub(self.start.addr().get())
    }

    pub fn allocate(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        let align = layout.align().max(MIN_ALIGN);
        let offset = self.table.allocate(layout.size(), align)?;
        Some(self.block(offset))
    }

    /// Allocates a block of a class, and of no other one.
    pub fn allocate_chunk(&mut self, class: usize) -> Option<NonNull<u8>> {
        let offset = self.table.allocate_from(class)?;
        Some(self.block(offset))
    }

    /// Allocates a block that the functions for other blocks ignore.
    pub fn allocate_system_block(&mut self) -> Option<NonNull<u8>> {
        let offset = self.table.allocate_system_block()?;
        Some(self.block(offset))
    }

    pub fn free_system_block(&mut self, block: NonNull<u8>) {
        let offset = self.offset(block.as_ptr());
        self.table.free_system_block(offset);
    }

    #[track_caller]
    pub fn free(&mut self, block: NonNull<u8>) {
        let offset = self.offset(block.as_ptr());
        assert!(
            self.table.free(offset),
            "{block:p} is not a block of this heap"
        );
    }

    /// Changes the size of a block where it is, if that is possible. See [`PageTable::resize`].
    fn resize(&mut self, block: NonNull<u8>, layout: Layout, must_stay: bool) -> bool {
        let offset = self.offset(block.as_ptr());
        block.addr().get().is_multiple_of(layout.align())
            && self.table.resize(offset, layout.size(), must_stay)
    }
}

impl StandardAllocator {
    /// The least memory that [`Self::initialize`] takes.
    #[doc(alias = "MinimumAllocatorSize")]
    pub const MIN_SIZE: usize = 4 * PAGE_SIZE;

    /// Creates a heap without memory. All allocations fail.
    pub const fn new() -> Self {
        Self {
            heap: Mutex::new(Heap::empty()),
            caches: Caches::new(),
        }
    }

    /// Gives the heap its memory.
    ///
    /// # Panics
    ///
    /// Panics if the heap has memory already, or if there are less than [`Self::MIN_SIZE`] bytes.
    #[doc(alias = "Initialize")]
    pub fn initialize(&self, memory: &'static mut [u8]) {
        drop(self.set_memory(memory));
    }

    /// Returns the heap, which is still locked.
    fn set_memory(&self, memory: &'static mut [u8]) -> MutexGuard<'_, Heap> {
        assert!(
            memory.len() >= Self::MIN_SIZE,
            "not enough memory for a heap"
        );
        let mut heap = self.heap.lock();
        assert!(heap.table.is_empty(), "the heap has memory already");
        *heap = Heap::new(memory);
        heap
    }

    /// Gives the heap its memory, and lets every thread keep some free blocks of up to 2720 bytes.
    ///
    /// Threads then rarely wait for each other. This needs 1 KiB for each thread that allocates, and
    /// one thread-local slot. The threads together keep up to half of the memory, but none of them
    /// more than an eighth or 2 MiB. Other threads cannot get these blocks until the thread ends or
    /// calls [`Self::clear_thread_cache`].
    ///
    /// # Panics
    ///
    /// Panics in the same cases as [`Self::initialize`], or if all thread-local slots are in use.
    #[doc(alias = "Initialize")]
    pub fn initialize_with_thread_cache(&'static self, memory: &'static mut [u8]) {
        let heap = self.set_memory(memory);
        // SAFETY: The heap had no memory, so the caches are off. The lock keeps others from getting
        // to this place, because only one can be the first.
        unsafe { self.caches.enable(&self.heap, &heap) };
    }

    /// Takes the memory of the heap away. It can get new memory afterwards.
    ///
    /// # Safety
    ///
    /// No block may be in use, no other thread may use the heap meanwhile, and all other threads that
    /// have used a heap with a thread cache must have ended.
    #[doc(alias = "Finalize")]
    pub unsafe fn finalize(&self) -> &'static mut [MaybeUninit<u8>] {
        // SAFETY: The caller promises that there are no other users.
        unsafe { self.caches.disable() };
        let heap = core::mem::replace(&mut *self.heap.lock(), Heap::empty());
        // SAFETY: The memory came from a reference that lasts forever, and with the heap and the
        // blocks its last users are gone. It is null for a heap without memory.
        unsafe { heap.memory.as_mut() }.unwrap_or_default()
    }

    /// Allocates a block, or returns nothing if there is no room.
    ///
    /// A size of zero is the same as one. Every block is aligned to 16 bytes at least.
    #[doc(alias = "Allocate")]
    pub fn allocate(&self, layout: Layout) -> Option<NonNull<u8>> {
        self.caches.prepare();
        match self.caches.with(|cache| cache.allocate(layout)) {
            Some(Some(block)) => return Some(block),
            // What the thread keeps may be enough for the block.
            Some(None) => self.caches.remove(),
            None => {}
        }
        self.heap.lock().allocate(layout)
    }

    /// Frees a block.
    ///
    /// # Panics
    ///
    /// Panics if there is no block at that address. With a thread cache this can happen later, when
    /// the thread gives its blocks back.
    ///
    /// # Safety
    ///
    /// The block must be from this heap and not be used any more.
    #[doc(alias = "Free")]
    pub unsafe fn free(&self, block: NonNull<u8>) {
        // SAFETY: The caller upholds the contract.
        let freed = self.caches.with(|cache| unsafe { cache.free(block) });
        if freed.is_none() {
            self.heap.lock().free(block);
        }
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
        let old_size = self.size_of(block.as_ptr())?;
        if self.heap.lock().resize(block, layout, false) {
            return Some(block);
        }
        let Some(new) = self.allocate(layout) else {
            // The block may still be good enough where it is.
            let stays = self.heap.lock().resize(block, layout, true);
            return stays.then_some(block);
        };
        // SAFETY: Both blocks have at least that size, and they do not overlap.
        unsafe { new.copy_from_nonoverlapping(block, old_size.min(layout.size())) };
        // SAFETY: The caller does not use the old block any more.
        unsafe { self.free(block) };
        Some(new)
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
        let mut heap = self.heap.lock();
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
        let heap = self.heap.lock();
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
        self.heap.lock().table.statistics()
    }

    /// Calls `f` with every block and its size. It must not use the heap.
    ///
    /// Free blocks that other threads keep count as blocks.
    #[doc(alias = "WalkAllocatedBlocks")]
    pub fn for_each_block(&self, mut f: impl FnMut(NonNull<u8>, usize)) {
        self.clear_thread_cache();
        let heap = self.heap.lock();
        heap.table
            .for_each_block(|offset, size| f(heap.block(offset), size));
    }

    /// Gives back the free blocks that the current thread keeps.
    #[doc(alias = "ClearThreadCache")]
    pub fn clear_thread_cache(&self) {
        self.caches.with(|cache| cache.flush());
    }

    /// Returns a summary of all blocks. Two of them are the same if the heap has the same blocks,
    /// which is a simple way to find leaks.
    #[doc(alias = "Hash")]
    pub fn summary(&self) -> AllocatorSummary {
        let mut summary = AllocatorSummary::default();
        let mut hash: Sha1 = Sha1::new();
        self.for_each_block(|block, size| {
            hash.update(&(block.addr().get() as u64).to_le_bytes());
            hash.update(&(size as u64).to_le_bytes());
            summary.count += 1;
            summary.size += size;
        });
        let hash = hash.finish();
        summary.hash = u64::from_le_bytes(*hash.first_chunk().expect("a hash is longer"));
        summary
    }
}

/// What [`StandardAllocator::summary`] returns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(alias = "AllocatorHash")]
pub struct AllocatorSummary {
    /// The number of blocks.
    #[doc(alias = "allocated_count")]
    pub count: usize,
    /// The size of all blocks together.
    #[doc(alias = "allocated_size")]
    pub size: usize,
    /// A hash of the addresses and sizes of all blocks.
    pub hash: u64,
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

// SAFETY: As above. The memory stays with the heap wherever the value is, and `finalize` has a contract
// about blocks in use.
unsafe impl Allocator for StandardAllocator {
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        let block = self.allocate(layout).ok_or(AllocError)?;
        Ok(NonNull::slice_from_raw_parts(block, layout.size()))
    }

    unsafe fn deallocate(&self, block: NonNull<u8>, _layout: Layout) {
        // SAFETY: The caller does not use the block any more.
        unsafe { self.free(block) };
    }

    unsafe fn grow(
        &self,
        block: NonNull<u8>,
        _old_layout: Layout,
        new_layout: Layout,
    ) -> Result<NonNull<[u8]>, AllocError> {
        // SAFETY: The caller upholds the contract.
        let block = unsafe { self.reallocate(block, new_layout) }.ok_or(AllocError)?;
        Ok(NonNull::slice_from_raw_parts(block, new_layout.size()))
    }

    unsafe fn shrink(
        &self,
        block: NonNull<u8>,
        old_layout: Layout,
        new_layout: Layout,
    ) -> Result<NonNull<[u8]>, AllocError> {
        // SAFETY: The caller upholds the contract, which is the same.
        unsafe { self.grow(block, old_layout, new_layout) }
    }
}
