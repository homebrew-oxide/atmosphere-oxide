// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Free chunks that threads keep for themselves, so that most small blocks need no lock.
//!
//! The record of a thread is in the heap, and a thread-local slot has its address. The chunks of
//! each class are a list that goes through the chunks. The addresses in it are mixed with a random
//! number, so that a bug that writes to a free block does not get far.

use core::alloc::Layout;
use core::cell::UnsafeCell;
use core::fmt;
use core::num::NonZeroUsize;
use core::ptr::{NonNull, with_exposed_provenance_mut};
use core::sync::atomic::{
    AtomicBool, AtomicU8, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

use ams_os::{Mutex, random_u64, thread::ThreadLocalSlot};

use crate::page_table::{
    CLASS_COUNT, MAX_SYSTEM_BLOCK_SIZE, MIN_ALIGN, PAGE_SIZE, chunk_size, classes,
};
use crate::standard_allocator::Heap;

/// A thread never takes more chunks than that at once.
const MAX_REFILL: u8 = 64;

/// What all threads need for their caches.
pub struct CacheShare {
    slot: ThreadLocalSlot,
    heap: &'static Mutex<Heap>,
    start: NonNull<u8>,
    /// The classes of the pages, see [`Heap::parts`].
    page_classes: &'static [AtomicU8],
    cache_count: AtomicUsize,
}

// SAFETY: The start is only an address in the memory of the heap, which belongs to no thread.
unsafe impl Send for CacheShare {}
// SAFETY: As above.
unsafe impl Sync for CacheShare {}

/// The caches of a heap, if it has some.
pub struct Caches {
    is_enabled: AtomicBool,
    share: UnsafeCell<Option<CacheShare>>,
}

// SAFETY: `share` only changes while `is_enabled` is false.
unsafe impl Sync for Caches {}

impl Caches {
    pub const fn new() -> Self {
        Self {
            is_enabled: AtomicBool::new(false),
            share: UnsafeCell::new(None),
        }
    }

    /// Lets threads have caches.
    ///
    /// # Panics
    ///
    /// Panics if there is no free thread-local slot.
    ///
    /// # Safety
    ///
    /// The caches must be off, and no other thread may turn them on or off meanwhile.
    pub unsafe fn enable(&'static self, lock: &'static Mutex<Heap>, heap: &Heap) {
        let slot = ThreadLocalSlot::new(Some(end_of_thread));
        let (start, page_classes) = heap.parts();
        let share = CacheShare {
            slot: slot.expect("a thread-local slot for the heap"),
            heap: lock,
            start,
            page_classes,
            cache_count: AtomicUsize::new(0),
        };
        // SAFETY: Nobody has a reference while the caches are off.
        unsafe { *self.share.get() = Some(share) };
        self.is_enabled.store(true, Release);
    }

    /// Ends the caches without a look at the chunks in them.
    ///
    /// # Safety
    ///
    /// No other thread may use the caches meanwhile, and no cached chunk may be used again.
    pub unsafe fn disable(&self) {
        self.is_enabled.store(false, Relaxed);
        // SAFETY: The caller promises that nobody has a reference.
        unsafe { *self.share.get() = None };
    }

    fn share(&self) -> Option<&'static CacheShare> {
        if !self.is_enabled.load(Acquire) {
            return None;
        }
        // SAFETY: Only `enable` sets the flag, and it takes a reference that lasts forever. The value
        // stays as it is until `disable`, after which nobody uses it.
        unsafe { (*self.share.get()).as_ref() }
    }

    /// Calls `f` with the cache of the thread if it has one. `f` must not get to the cache in
    /// another way.
    pub fn with<R>(&self, f: impl FnOnce(&mut ThreadCache) -> R) -> Option<R> {
        let cache = with_exposed_provenance_mut::<ThreadCache>(self.share()?.slot.get());
        // SAFETY: The slot is zero or has a cache that only this thread uses, and `f` keeps to its
        // side of the contract.
        unsafe { cache.as_mut() }.map(f)
    }

    /// Makes a cache for the thread if it can have one and has none.
    pub fn prepare(&self) {
        if let Some(share) = self.share()
            && share.slot.get() == 0
        {
            let Some(place) = share.heap.lock().allocate_system_block() else {
                return;
            };
            let place = place.cast::<ThreadCache>();
            // SAFETY: The block is new and large enough.
            unsafe { place.write(ThreadCache::new(share)) };
            share.cache_count.fetch_add(1, Relaxed);
            share.slot.set(place.as_ptr().expose_provenance());
        }
    }

    /// Gives back all that the thread has, and its cache.
    pub fn remove(&self) {
        if let Some(share) = self.share() {
            let cache = share.slot.get();
            share.slot.set(0);
            if cache != 0 {
                end_of_thread(cache);
            }
        }
    }
}

impl fmt::Debug for Caches {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.share().map(|share| share.cache_count.load(Relaxed));
        f.debug_struct("Caches").field("count", &count).finish()
    }
}

/// Removes a cache that no slot has any more.
#[doc(alias = "ThreadDestroy")]
fn end_of_thread(cache: usize) {
    let place = NonNull::new(with_exposed_provenance_mut::<ThreadCache>(cache));
    let place = place.expect("only threads with a cache come here");
    // SAFETY: The value comes from the slot, so this is a cache and nobody else uses it.
    let cache = unsafe { &mut *place.as_ptr() };
    cache.flush();
    let share = cache.share;
    share.cache_count.fetch_sub(1, Relaxed);
    share.heap.lock().free_system_block(place.cast());
}

#[derive(Clone, Copy)]
struct Chunks {
    /// The mixed address of the first chunk if there is one.
    first: usize,
    count: u32,
    /// How many chunks the thread takes when it has none.
    refill: u8,
}

/// The free chunks of one thread.
#[doc(alias("TlsHeapCache", "CachedHeap"))]
pub struct ThreadCache {
    share: &'static CacheShare,
    key: usize,
    /// The size of all chunks.
    size: usize,
    chunks: [Chunks; CLASS_COUNT],
}

const _: () = {
    assert!(size_of::<ThreadCache>() <= MAX_SYSTEM_BLOCK_SIZE);
    assert!(align_of::<ThreadCache>() <= MIN_ALIGN);
};

impl ThreadCache {
    fn new(share: &'static CacheShare) -> Self {
        Self {
            share,
            key: random_u64() as usize,
            size: 0,
            chunks: core::array::from_fn(|class| Chunks {
                first: 0,
                count: 0,
                refill: match class {
                    0..3 => MAX_REFILL,
                    3..6 => MAX_REFILL / 2,
                    6..9 => MAX_REFILL / 4,
                    _ => 1,
                },
            }),
        }
    }

    /// The most that the thread may keep.
    #[doc(alias = "CheckCachedSize")]
    fn limit(&self) -> usize {
        const MAX: usize = 2 << 20;

        let total = self.share.page_classes.len() * PAGE_SIZE;
        let threads = self.share.cache_count.load(Relaxed).max(1);
        (total / 8).min(MAX).min(total / 2 / threads)
    }

    pub fn allocate(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        let Some(class) = classes(layout.size(), layout.align().max(MIN_ALIGN)).next() else {
            // A block of that size may need the pages that the cached chunks are in.
            if layout.size() >= self.share.page_classes.len() * PAGE_SIZE / 4 {
                self.flush();
            }
            return self.share.heap.lock().allocate(layout);
        };
        if let Some(block) = self.pop(class) {
            return Some(block);
        }

        let limit = (self.limit() / chunk_size(class)).max(1);
        let refill = &mut self.chunks[class].refill;
        let count = usize::from(*refill).min(limit);
        *refill = (*refill + 1).min(MAX_REFILL);
        let mut heap = self.share.heap.lock();
        let Some(block) = heap.allocate_chunk(class) else {
            // The heap may have larger chunks.
            return heap.allocate(layout);
        };
        for chunk in core::iter::from_fn(|| heap.allocate_chunk(class)).take(count - 1) {
            // SAFETY: The chunk is new.
            unsafe { self.push(class, chunk) };
        }
        Some(block)
    }

    /// Keeps a chunk, or frees a large block.
    ///
    /// # Panics
    ///
    /// Panics if there is no block at that address. The cache does not notice this for chunks, but
    /// panics when it gives them back.
    ///
    /// # Safety
    ///
    /// The block must be from the heap and not be used any more.
    pub unsafe fn free(&mut self, block: NonNull<u8>) {
        let offset = block
            .addr()
            .get()
            .wrapping_sub(self.share.start.addr().get());
        let class = self.share.page_classes.get(offset / PAGE_SIZE);
        // The class of a page only changes if all chunks in it are free, so this is the current one.
        let class = class.map_or(0, |class| class.load(Relaxed));
        let Some(class) = usize::from(class).checked_sub(1) else {
            self.share.heap.lock().free(block);
            return;
        };
        // SAFETY: The caller gives up the chunk.
        unsafe { self.push(class, block) };
        if self.size > self.limit() {
            let size = |class: &usize| self.chunks[*class].count as usize * chunk_size(*class);
            let largest = (0..CLASS_COUNT).max_by_key(size);
            self.flush_class(largest.expect("there are classes"));
        }
    }

    /// # Safety
    ///
    /// The chunk must have that class and not be in use.
    unsafe fn push(&mut self, class: usize, chunk: NonNull<u8>) {
        let chunks = &mut self.chunks[class];
        // SAFETY: Nobody else uses the chunk, which has room for the address and its alignment.
        unsafe { chunk.cast::<usize>().write(chunks.first) };
        chunks.first = chunk.addr().get() ^ self.key;
        chunks.count += 1;
        self.size += chunk_size(class);
    }

    fn pop(&mut self, class: usize) -> Option<NonNull<u8>> {
        let chunks = &mut self.chunks[class];
        chunks.count = chunks.count.checked_sub(1)?;
        self.size -= chunk_size(class);
        let address = NonZeroUsize::new(chunks.first ^ self.key).expect("the list is damaged");
        let chunk = self.share.start.with_addr(address);
        // SAFETY: `push` wrote the address to the chunk, and nobody has used it since.
        chunks.first = unsafe { chunk.cast::<usize>().read() };
        Some(chunk)
    }

    fn flush_class(&mut self, class: usize) {
        if self.chunks[class].count > 0 {
            let mut heap = self.share.heap.lock();
            while let Some(chunk) = self.pop(class) {
                heap.free(chunk);
            }
        }
    }

    /// Gives all chunks back to the heap.
    #[doc(alias = "ReleaseAllCache")]
    pub fn flush(&mut self) {
        for class in 0..CLASS_COUNT {
            self.flush_class(class);
        }
    }
}
