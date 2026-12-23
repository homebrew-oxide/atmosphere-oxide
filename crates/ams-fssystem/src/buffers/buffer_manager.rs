// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;

use ams_fs::{BufferAttribute, BufferManager, CacheHandle};
use ams_os::Mutex;
use ams_results::{Result, fs};

use super::BuddyHeap;

/// A cache that is only alive as long as nobody needs its memory.
#[derive(Debug)]
struct Entry {
    handle: CacheHandle,
    buffer: &'static mut [u8],
    attribute: BufferAttribute,
}

/// The number and size of the caches with one attribute.
#[derive(Debug)]
#[doc(alias = "AttrInfo")]
struct Group {
    attribute: BufferAttribute,
    cache_count: usize,
    cache_size: usize,
}

#[derive(Debug)]
struct CacheHandleTable {
    /// In the order of their handles, so the oldest is the first.
    entries: Vec<Entry>,
    max_entry_count: usize,
    groups: Vec<Group>,
    total_size: usize,
    last_handle: u64,
}

impl CacheHandleTable {
    fn new(max_entry_count: usize) -> Result<Self> {
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(max_entry_count)
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_BUFFER_MANAGER_A)?;
        Ok(Self {
            entries,
            max_entry_count,
            groups: Vec::new(),
            total_size: 0,
            last_handle: 0,
        })
    }

    #[doc(alias = "PublishCacheHandle")]
    fn next_handle(&mut self) -> CacheHandle {
        self.last_handle += 1;
        CacheHandle(self.last_handle)
    }

    /// Adds a cache, or returns the buffer when there is no room.
    fn register(
        &mut self,
        buffer: &'static mut [u8],
        attribute: BufferAttribute,
    ) -> Result<CacheHandle, &'static mut [u8]> {
        if self.entries.len() == self.max_entry_count {
            return Err(buffer);
        }
        let group = self.groups.iter_mut();
        match group.into_iter().find(|group| group.attribute == attribute) {
            Some(group) => {
                group.cache_count += 1;
                group.cache_size += buffer.len();
            }
            None => {
                if self.groups.try_reserve(1).is_err() {
                    return Err(buffer);
                }
                self.groups.push(Group {
                    attribute,
                    cache_count: 1,
                    cache_size: buffer.len(),
                });
            }
        }
        self.total_size += buffer.len();
        let handle = self.next_handle();
        self.entries.push(Entry {
            handle,
            buffer,
            attribute,
        });
        Ok(handle)
    }

    fn unregister(&mut self, handle: CacheHandle) -> Option<&'static mut [u8]> {
        let index = self
            .entries
            .binary_search_by_key(&handle, |entry| entry.handle);
        Some(self.remove(index.ok()?))
    }

    /// Removes the oldest cache of a group that has enough others, or else the oldest one.
    fn unregister_oldest(&mut self) -> Option<&'static mut [u8]> {
        if self.entries.is_empty() {
            return None;
        }
        let min_count = self.max_entry_count / 16;
        let min_size = min_count * 0x100;
        let index = self.entries.iter().position(|entry| {
            self.groups.iter().any(|group| {
                group.attribute == entry.attribute
                    && min_count < group.cache_count
                    && min_size + entry.buffer.len() <= group.cache_size
            })
        });
        Some(self.remove(index.unwrap_or(0)))
    }

    #[doc(alias = "UnregisterCore")]
    fn remove(&mut self, index: usize) -> &'static mut [u8] {
        let entry = self.entries.remove(index);
        let mut groups = self.groups.iter_mut();
        if let Some(group) = groups.find(|group| group.attribute == entry.attribute) {
            group.cache_count -= 1;
            group.cache_size -= entry.buffer.len();
        }
        self.total_size -= entry.buffer.len();
        entry.buffer
    }
}

#[derive(Debug)]
struct State {
    heap: BuddyHeap,
    caches: CacheHandleTable,
    free_size_peak: usize,
    total_allocatable_size_peak: usize,
    retried_count: usize,
}

impl State {
    fn total_allocatable_size(&self) -> usize {
        self.heap.free_size() + self.caches.total_size
    }

    fn update_peak(&mut self) {
        let size = self.total_allocatable_size();
        self.total_allocatable_size_peak = self.total_allocatable_size_peak.min(size);
    }

    /// Frees the memory of an old cache. Returns whether there was one.
    fn drop_oldest_cache(&mut self) -> bool {
        self.retried_count += 1;
        match self.caches.unregister_oldest() {
            Some(buffer) => {
                self.heap.free(buffer);
                true
            }
            None => false,
        }
    }
}

/// The buffer manager of the file system.
#[derive(Debug)]
pub struct FileSystemBufferManager {
    state: Mutex<State>,
    total_size: usize,
}

impl FileSystemBufferManager {
    /// Creates a buffer manager that keeps up to `max_cache_count` caches in `memory`. The largest
    /// buffer has `block_size << order_max` bytes. By default a buffer can have all of the memory.
    ///
    /// # Errors
    ///
    /// [`ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_BUFFER_MANAGER_A`](fs::ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_BUFFER_MANAGER_A)
    /// and [`ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_BUDDY_HEAP_A`](fs::ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_BUDDY_HEAP_A)
    /// if there is no memory for the lists.
    ///
    /// # Panics
    ///
    /// Panics if [`BuddyHeap::new`] refuses the memory or the sizes.
    #[doc(alias = "Initialize")]
    pub fn new(
        max_cache_count: usize,
        memory: &'static mut [u8],
        block_size: usize,
        order_max: Option<u32>,
    ) -> Result<Self> {
        let caches = CacheHandleTable::new(max_cache_count)?;
        let order_max =
            order_max.unwrap_or_else(|| BuddyHeap::order_max_for(memory.len(), block_size));
        let heap = BuddyHeap::new(memory, block_size, order_max)?;
        let total_size = heap.free_size();
        Ok(Self {
            state: Mutex::new(State {
                heap,
                caches,
                free_size_peak: total_size,
                total_allocatable_size_peak: total_size,
                retried_count: 0,
            }),
            total_size,
        })
    }
}

impl BufferManager for FileSystemBufferManager {
    fn allocate_buffer(&self, size: usize, _: BufferAttribute) -> Option<&'static mut [u8]> {
        let mut state = self.state.lock();
        let order = state.heap.order_for(size)?;
        loop {
            if let Some(buffer) = state.heap.allocate(order) {
                state.free_size_peak = state.free_size_peak.min(state.heap.free_size());
                state.update_peak();
                return Some(buffer);
            }
            if !state.drop_oldest_cache() {
                return None;
            }
        }
    }

    fn deallocate_buffer(&self, buffer: &'static mut [u8]) {
        self.state.lock().heap.free(buffer);
    }

    fn register_cache(
        &self,
        mut buffer: &'static mut [u8],
        attribute: BufferAttribute,
    ) -> CacheHandle {
        let mut state = self.state.lock();
        loop {
            match state.caches.register(buffer, attribute) {
                Ok(handle) => return handle,
                Err(refused) => buffer = refused,
            }
            if !state.drop_oldest_cache() {
                state.heap.free(buffer);
                return state.caches.next_handle();
            }
        }
    }

    fn acquire_cache(&self, handle: CacheHandle) -> Option<&'static mut [u8]> {
        let mut state = self.state.lock();
        let buffer = state.caches.unregister(handle)?;
        state.update_peak();
        Some(buffer)
    }

    fn total_size(&self) -> usize {
        self.total_size
    }

    fn free_size(&self) -> usize {
        self.state.lock().heap.free_size()
    }

    fn total_allocatable_size(&self) -> usize {
        self.state.lock().total_allocatable_size()
    }

    fn free_size_peak(&self) -> usize {
        self.state.lock().free_size_peak
    }

    fn total_allocatable_size_peak(&self) -> usize {
        self.state.lock().total_allocatable_size_peak
    }

    fn retried_count(&self) -> usize {
        self.state.lock().retried_count
    }

    fn clear_peak(&self) {
        let mut state = self.state.lock();
        state.free_size_peak = state.heap.free_size();
        state.total_allocatable_size_peak = state.total_allocatable_size();
        state.retried_count = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffers::tests::leak;
    use std::vec::Vec;

    const BLOCK: usize = 0x400;
    const GROUP: BufferAttribute = BufferAttribute { level: 1 };

    fn manager(max_cache_count: usize, blocks: usize) -> FileSystemBufferManager {
        let memory = leak(BLOCK * blocks);
        FileSystemBufferManager::new(max_cache_count, memory, BLOCK, None).unwrap()
    }

    fn buffer(manager: &FileSystemBufferManager, value: u8) -> &'static mut [u8] {
        let buffer = manager.allocate_buffer(BLOCK, GROUP).unwrap();
        buffer.fill(value);
        buffer
    }

    #[test]
    fn a_cache_can_be_acquired_once() {
        let manager = manager(4, 8);
        let handle = manager.register_cache(buffer(&manager, 7), GROUP);
        assert_eq!(manager.free_size(), BLOCK * 7);
        assert_eq!(manager.total_allocatable_size(), BLOCK * 8);
        let buffer = manager.acquire_cache(handle).unwrap();
        assert!(buffer.iter().all(|&byte| byte == 7));
        assert!(manager.acquire_cache(handle).is_none());
        assert_eq!(manager.total_allocatable_size(), BLOCK * 7);
        manager.deallocate_buffer(buffer);
        assert_eq!(manager.free_size(), manager.total_size());
        assert_eq!(manager.free_size_peak(), BLOCK * 7);
    }

    #[test]
    fn old_caches_make_room() {
        let manager = manager(4, 8);
        let handles: Vec<_> = (0..4)
            .map(|value| manager.register_cache(buffer(&manager, value), GROUP))
            .collect();
        // The table is full, so the first one goes.
        let last = manager.register_cache(buffer(&manager, 4), GROUP);
        assert!(manager.acquire_cache(handles[0]).is_none());
        assert_eq!(manager.retried_count(), 1);

        let all = manager.allocate_buffer(BLOCK * 8, GROUP).unwrap();
        assert_eq!(all.len(), BLOCK * 8);
        assert!(manager.acquire_cache(last).is_none());
        assert!(manager.allocate_buffer(1, GROUP).is_none());
        assert!(manager.allocate_buffer(BLOCK * 8 + 1, GROUP).is_none());
        manager.deallocate_buffer(all);
        manager.clear_peak();
        assert_eq!(manager.retried_count(), 0);
        assert_eq!(manager.total_allocatable_size_peak(), BLOCK * 8);
    }

    #[test]
    fn a_small_group_keeps_its_caches() {
        let manager = manager(32, 64);
        let small = BufferAttribute { level: 2 };
        let first = manager.register_cache(buffer(&manager, 1), small);
        let others: Vec<_> = (0..31)
            .map(|value| manager.register_cache(buffer(&manager, value), GROUP))
            .collect();
        manager.register_cache(buffer(&manager, 9), GROUP);
        assert!(manager.acquire_cache(others[0]).is_none());
        assert!(manager.acquire_cache(first).is_some());
    }

    #[test]
    fn without_caches_a_registered_buffer_is_freed() {
        let manager = manager(0, 8);
        let handle = manager.register_cache(buffer(&manager, 1), GROUP);
        assert_eq!(manager.free_size(), manager.total_size());
        assert!(manager.acquire_cache(handle).is_none());
    }
}
