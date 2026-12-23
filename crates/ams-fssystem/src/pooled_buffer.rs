// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory for a short time, from one pool for the whole program.

use core::mem;
use core::ops::{Deref, DerefMut, Range};
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ams_os::{Mutex, thread};
use ams_results::Result;
use ams_util::TimeSpan;

use crate::buffers::BuddyHeap;

#[doc(alias = "BufferPoolAlignment")]
pub const BUFFER_POOL_ALIGNMENT: usize = 0x1000;

const RETRY_WAIT: TimeSpan = TimeSpan::from_millis(10);

#[doc(alias = "HeapBlockSize")]
const BLOCK_SIZE: usize = BUFFER_POOL_ALIGNMENT;
/// A larger rest at the end of a buffer goes back to the pool.
#[doc(alias = "HeapAllocatableSizeTrim")]
const TRIM_SIZE: usize = BLOCK_SIZE << 3;
#[doc(alias = "HeapOrderMaxForLarge")]
const ORDER_MAX_LARGE: u32 = 10;

#[derive(Debug)]
struct Pool {
    heap: BuddyHeap,
    region: Range<usize>,
    free_size_peak: usize,
}

static POOL: Mutex<Option<Pool>> = Mutex::new(None);
static RETRIED_COUNT: AtomicUsize = AtomicUsize::new(0);
static REDUCED_COUNT: AtomicUsize = AtomicUsize::new(0);
static ADDITIONAL_DEVICE_REGION: Mutex<Option<Range<usize>>> = Mutex::new(None);

fn with_pool<R>(f: impl FnOnce(&mut Pool) -> R) -> R {
    f(POOL.lock().as_mut().expect("there is no buffer pool"))
}

/// Gives the pool its memory. That happens once, before the first [`PooledBuffer`].
///
/// # Errors
///
/// [`ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_BUDDY_HEAP_A`](ams_results::fs::ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_BUDDY_HEAP_A)
/// if there is no memory for the lists of the pool.
///
/// # Panics
///
/// Panics if the pool has memory already, or if the memory is not aligned to
/// [`BUFFER_POOL_ALIGNMENT`].
#[doc(alias = "InitializeBufferPool")]
pub fn initialize_buffer_pool(memory: &'static mut [u8]) -> Result {
    let mut pool = POOL.lock();
    assert!(pool.is_none(), "there is a buffer pool already");
    let start = memory.as_ptr().addr();
    let region = start..start + memory.len();
    assert!(start.is_multiple_of(BUFFER_POOL_ALIGNMENT));
    *pool = Some(Pool {
        heap: BuddyHeap::new(memory, BLOCK_SIZE, ORDER_MAX_LARGE + 1)?,
        free_size_peak: region.len(),
        region,
    });
    Ok(())
}

/// Returns whether a buffer is from the pool.
#[doc(alias = "IsPooledBuffer")]
pub fn is_pooled_buffer(buffer: &[u8]) -> bool {
    let pool = POOL.lock();
    let address = buffer.as_ptr().addr();
    pool.as_ref()
        .is_some_and(|pool| pool.region.contains(&address))
}

/// Returns how often a buffer had to wait for memory.
#[doc(alias = "GetPooledBufferRetriedCount")]
pub fn pooled_buffer_retried_count() -> usize {
    RETRIED_COUNT.load(Relaxed)
}

/// Returns how often a buffer was smaller than the ideal size.
#[doc(alias = "GetPooledBufferReduceAllocationCount")]
pub fn pooled_buffer_reduced_count() -> usize {
    REDUCED_COUNT.load(Relaxed)
}

/// Returns the smallest size of the free memory so far.
#[doc(alias = "GetPooledBufferFreeSizePeak")]
pub fn pooled_buffer_free_size_peak() -> usize {
    POOL.lock().as_ref().map_or(0, |pool| pool.free_size_peak)
}

#[doc(alias = "ClearPooledBufferPeak")]
pub fn clear_pooled_buffer_peak() {
    with_pool(|pool| pool.free_size_peak = pool.heap.free_size());
    RETRIED_COUNT.store(0, Relaxed);
    REDUCED_COUNT.store(0, Relaxed);
}

/// Names another region that devices can use directly. There can be one at a time, and while there is
/// one this does nothing.
#[doc(alias = "RegisterAdditionalDeviceAddress")]
pub fn register_additional_device_region(region: Range<usize>) {
    ADDITIONAL_DEVICE_REGION.lock().get_or_insert(region);
}

/// Forgets the additional region if it begins at `address`.
#[doc(alias = "UnregisterAdditionalDeviceAddress")]
pub fn unregister_additional_device_region(address: usize) {
    ADDITIONAL_DEVICE_REGION
        .lock()
        .take_if(|region| region.start == address);
}

#[doc(alias = "IsAdditionalDeviceAddress")]
pub fn is_in_additional_device_region(buffer: &[u8]) -> bool {
    let region = ADDITIONAL_DEVICE_REGION.lock();
    let address = buffer.as_ptr().addr();
    region
        .as_ref()
        .is_some_and(|region| region.contains(&address))
}

/// Returns whether devices can use a buffer directly.
#[doc(alias = "IsDeviceAddress")]
pub fn is_device_buffer(buffer: &[u8]) -> bool {
    is_pooled_buffer(buffer) || is_in_additional_device_region(buffer)
}

/// A buffer from the pool. It goes back when it is dropped.
///
/// The content is what the last owner has left there.
#[derive(Debug, Default)]
pub struct PooledBuffer(&'static mut [u8]);

impl PooledBuffer {
    /// The largest size of a buffer from [`new`](Self::new).
    #[doc(alias = "GetAllocatableSizeMax")]
    pub const MAX_SIZE: usize = BLOCK_SIZE << 7;
    /// The largest size of a buffer from [`new_large`](Self::new_large).
    #[doc(alias = "GetAllocatableParticularlyLargeSizeMax")]
    pub const MAX_LARGE_SIZE: usize = BLOCK_SIZE << ORDER_MAX_LARGE;

    /// Allocates a buffer with at least `required_size` bytes. It gets `ideal_size` bytes if that is
    /// possible without using more than half of the largest free page. If the pool has too little
    /// memory, this waits until others give back theirs.
    ///
    /// # Panics
    ///
    /// Panics if there is no pool, or if `required_size` is larger than [`MAX_SIZE`](Self::MAX_SIZE).
    #[doc(alias = "Allocate")]
    pub fn new(ideal_size: usize, required_size: usize) -> Self {
        Self::allocate(ideal_size, required_size, Self::MAX_SIZE)
    }

    /// Like [`new`](Self::new), with the limit [`MAX_LARGE_SIZE`](Self::MAX_LARGE_SIZE).
    ///
    /// # Panics
    ///
    /// Panics if there is no pool, or if `required_size` is larger than the limit.
    #[doc(alias = "AllocateParticularlyLarge")]
    pub fn new_large(ideal_size: usize, required_size: usize) -> Self {
        Self::allocate(ideal_size, required_size, Self::MAX_LARGE_SIZE)
    }

    #[doc(alias = "AllocateCore")]
    fn allocate(ideal_size: usize, required_size: usize, max_size: usize) -> Self {
        assert!(required_size <= max_size, "the pool has no such buffers");
        let target_size = ideal_size.max(required_size).min(max_size);
        let mut buffer = loop {
            if let Some(buffer) = with_pool(|pool| pool.allocate(target_size, required_size)) {
                break Self(buffer);
            }
            thread::sleep(RETRY_WAIT);
            RETRIED_COUNT.fetch_add(1, Relaxed);
        };
        if buffer.len() >= target_size + TRIM_SIZE {
            buffer.shrink(target_size.next_multiple_of(TRIM_SIZE));
        }
        if buffer.len() < target_size.min(Self::MAX_SIZE) {
            REDUCED_COUNT.fetch_add(1, Relaxed);
        }
        with_pool(|pool| pool.free_size_peak = pool.free_size_peak.min(pool.heap.free_size()));
        buffer
    }

    /// Gives back what is behind the first `size` bytes, in blocks of 4 KiB.
    #[doc(alias = "Shrink")]
    pub fn shrink(&mut self, size: usize) {
        let new_size = size.next_multiple_of(BLOCK_SIZE);
        if new_size >= self.0.len() {
            return;
        }
        with_pool(|pool| {
            while new_size < self.0.len() {
                let size = self.0.len();
                let page_size = (size - new_size)
                    .isolate_highest_one()
                    .min(size.isolate_lowest_one());
                let (rest, page) = mem::take(&mut self.0).split_at_mut(size - page_size);
                pool.heap.free(page);
                self.0 = rest;
            }
        });
    }
}

impl Pool {
    fn allocate(&mut self, target_size: usize, required_size: usize) -> Option<&'static mut [u8]> {
        // One buffer never gets more than half of what is there.
        let mut allocatable_size = self.heap.allocatable_size_max();
        if allocatable_size > BLOCK_SIZE {
            allocatable_size /= 2;
        }
        if allocatable_size < required_size {
            return None;
        }
        let order = self.heap.order_for(target_size.min(allocatable_size))?;
        self.heap.allocate(order)
    }
}

impl Drop for PooledBuffer {
    #[doc(alias = "Deallocate")]
    fn drop(&mut self) {
        self.shrink(0);
    }
}

impl Deref for PooledBuffer {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.0
    }
}

impl DerefMut for PooledBuffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        self.0
    }
}
