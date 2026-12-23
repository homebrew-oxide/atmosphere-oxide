// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// The group that a cache belongs to.
///
/// When memory is needed, the oldest caches go first, but every group keeps some of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BufferAttribute {
    #[doc(alias = "GetLevel")]
    pub level: i32,
}

impl BufferAttribute {
    #[doc(alias = "BufferLevelMin")]
    pub const LEVEL_MIN: i32 = 0;
}

/// A cache that [`BufferManager::register_cache`] returned.
#[doc(alias = "IBufferManager::CacheHandle")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CacheHandle(pub u64);

/// Hands out buffers, and keeps caches as long as nobody needs their memory.
///
/// Upstream passes addresses. Here a buffer is a reference that nobody else has, so the owner of a
/// buffer changes when it is allocated, given back, or turned into a cache.
#[doc(alias = "IBufferManager")]
pub trait BufferManager: Send + Sync {
    /// Allocates at least `size` bytes, or returns nothing when there is no memory.
    fn allocate_buffer(&self, size: usize, attribute: BufferAttribute)
    -> Option<&'static mut [u8]>;

    fn deallocate_buffer(&self, buffer: &'static mut [u8]);

    /// Keeps the content of a buffer until the memory is needed for something else.
    fn register_cache(&self, buffer: &'static mut [u8], attribute: BufferAttribute) -> CacheHandle;

    /// Returns the buffer of a cache if it still exists.
    fn acquire_cache(&self, handle: CacheHandle) -> Option<&'static mut [u8]>;

    #[doc(alias = "GetTotalSize")]
    fn total_size(&self) -> usize;

    #[doc(alias = "GetFreeSize")]
    fn free_size(&self) -> usize;

    /// Returns the size of the free memory and of all caches.
    #[doc(alias = "GetTotalAllocatableSize")]
    fn total_allocatable_size(&self) -> usize;

    /// Returns the smallest value of [`free_size`](Self::free_size) so far.
    #[doc(alias = "GetFreeSizePeak")]
    fn free_size_peak(&self) -> usize;

    /// Returns the smallest value of [`total_allocatable_size`](Self::total_allocatable_size) so
    /// far.
    #[doc(alias = "GetTotalAllocatableSizePeak")]
    fn total_allocatable_size_peak(&self) -> usize;

    /// Returns how often an allocation had to wait for memory.
    #[doc(alias = "GetRetriedCount")]
    fn retried_count(&self) -> usize;

    fn clear_peak(&self);
}
