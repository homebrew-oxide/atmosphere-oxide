// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_fs::{BufferAttribute, BufferManager, CacheHandle, OperationId, Storage};
use ams_os::{Mutex, MutexGuard};
use ams_results::{Result, fs};

use crate::PooledBuffer;
use crate::buffers::{allocate_buffer, enable_blocking_allocation};

/// The largest read that goes to the base storage in one piece.
const BULK_READ_SIZE_MAX: usize = 0x20_0000;

/// Keeps blocks of a storage in memory.
///
/// Small reads and writes go through a fixed number of caches, whose buffers a [`BufferManager`]
/// owns while nobody uses them. It can take the buffers of caches without changes at any time.
/// Reads and writes of several whole blocks go directly to the base storage.
///
/// Changes stay in memory until [`flush`](Storage::flush) or until a cache is needed for another
/// block. Dropping the storage discards them.
///
/// All methods can be called at the same time, but two threads that write to one block need a lock
/// around that. Otherwise each of them may load the block, and the changes of one are lost.
pub struct BufferedStorage<S> {
    base: S,
    buffer_manager: Arc<dyn BufferManager>,
    block_size: usize,
    caches: Box<[Cache]>,
    state: Mutex<State>,
    bulk_read_enabled: bool,
}

/// The part of a cache that does not need the lock on the state.
#[derive(Default)]
struct Cache {
    /// Empty while the buffer manager has the buffer.
    ///
    /// Only threads with a reference to the cache lock this, or a thread that has the lock on the
    /// state while there are none.
    buffer: Mutex<&'static mut [u8]>,
    is_dirty: AtomicBool,
}

struct State {
    base_size: i64,
    entries: Vec<Entry>,
    /// The caches without references. New blocks replace those at the front.
    #[doc(alias = "m_next_fetch_cache")]
    unused: VecDeque<usize>,
    /// The cache that was used last. Searches begin there.
    #[doc(alias = "m_next_acquire_cache")]
    last_used: usize,
}

/// What a cache holds.
#[derive(Clone, Default)]
struct Entry {
    /// The offset of the block, if there is one.
    offset: Option<i64>,
    is_valid: bool,
    reference_count: usize,
    /// Whether the buffer is in the cache and not with the buffer manager.
    has_buffer: bool,
    /// What the buffer manager gave for the buffer.
    handle: Option<CacheHandle>,
}

impl Entry {
    /// A cache that is in use counts as valid, as it can hold a block that others may use too.
    fn is_valid(&self) -> bool {
        self.is_valid || self.reference_count > 0
    }

    fn hits(&self, offset: i64, size: i64, block_size: usize) -> bool {
        self.offset.is_some_and(|start| {
            offset < start.saturating_add(block_size as i64) && start < offset.saturating_add(size)
        })
    }
}

impl<S: Storage> BufferedStorage<S> {
    /// Keeps up to `buffer_count` blocks of `block_size` bytes, which is a power of two.
    #[doc(alias = "Initialize")]
    pub fn new(
        base: S,
        buffer_manager: Arc<dyn BufferManager>,
        block_size: usize,
        buffer_count: usize,
    ) -> Result<Self> {
        assert!(block_size.is_power_of_two() && buffer_count > 0);
        let base_size = base.size()?;

        let out_of_memory = |_| fs::ALLOCATION_MEMORY_FAILED_IN_BUFFERED_STORAGE_A;
        let mut caches = Vec::new();
        let mut entries = Vec::new();
        let mut unused = VecDeque::new();
        caches
            .try_reserve_exact(buffer_count)
            .map_err(out_of_memory)?;
        entries
            .try_reserve_exact(buffer_count)
            .map_err(out_of_memory)?;
        unused
            .try_reserve_exact(buffer_count)
            .map_err(out_of_memory)?;
        caches.resize_with(buffer_count, Cache::default);
        entries.resize(buffer_count, Entry::default());
        unused.extend((0..buffer_count).rev());

        Ok(Self {
            base,
            buffer_manager,
            block_size,
            caches: caches.into_boxed_slice(),
            state: Mutex::new(State {
                base_size,
                entries,
                unused,
                last_used: 0,
            }),
            bulk_read_enabled: false,
        })
    }

    /// Reads up to 2 MiB from the base storage at once, even if the ends are not whole blocks.
    ///
    /// That needs a buffer from the pool.
    pub fn enable_bulk_read(&mut self) {
        self.bulk_read_enabled = true;
    }

    #[doc(alias = "GetBufferManager")]
    pub fn buffer_manager(&self) -> &Arc<dyn BufferManager> {
        &self.buffer_manager
    }

    /// Forgets all blocks and the changes to them.
    pub fn invalidate_caches(&self) {
        let mut cache = SharedCache::new(self);
        while cache.acquire_next_valid() {
            cache.invalidate();
        }
    }

    /// Makes room for a buffer when most of the memory holds changes.
    fn prepare_allocation(&self) -> Result {
        let threshold = self.buffer_manager.total_size() / 8;
        if self.buffer_manager.total_allocatable_size() < threshold {
            self.flush()?;
        }
        Ok(())
    }

    /// Keeps the changes to one block at most when memory gets low.
    fn control_dirtiness(&self) -> Result {
        let threshold = self.buffer_manager.total_size() / 4;
        if self.buffer_manager.total_allocatable_size() < threshold {
            let mut cache = SharedCache::new(self);
            let mut is_first = true;
            while cache.acquire_next_dirty() {
                if !is_first {
                    cache.flush()?;
                    cache.invalidate();
                }
                is_first = false;
            }
        }
        Ok(())
    }

    /// Writes the changes to a range back and forgets it.
    fn flush_and_invalidate(&self, offset: i64, size: usize) -> Result {
        let mut cache = SharedCache::new(self);
        while cache.acquire_next_overlapped(offset, size as i64) {
            cache.flush()?;
            cache.invalidate();
        }
        Ok(())
    }

    /// Returns how much of an access at `offset` fits in its cache, or how many whole blocks it
    /// has.
    fn next_size(&self, offset: i64, remaining_size: usize) -> usize {
        let block_offset = self.block_offset(offset);
        if block_offset != 0 {
            remaining_size.min(self.block_size - block_offset)
        } else if remaining_size < self.block_size {
            remaining_size
        } else {
            remaining_size & !(self.block_size - 1)
        }
    }

    fn block_offset(&self, offset: i64) -> usize {
        offset as usize & (self.block_size - 1)
    }

    fn align_down(&self, offset: i64) -> i64 {
        offset - self.block_offset(offset) as i64
    }

    fn base_size(&self) -> i64 {
        self.state.lock().base_size
    }

    /// Returns how much of an access is inside of the storage.
    fn clamp_size(&self, offset: i64, size: usize) -> Result<usize> {
        let base_size = self.base_size();
        if !(0..=base_size).contains(&offset) {
            return Err(fs::INVALID_OFFSET);
        }
        Ok(size.min((base_size - offset) as usize))
    }

    /// Reads whole blocks from the front of a range as long as they are in caches. Returns the
    /// number of bytes, and whether the block that follows should be in a cache.
    #[doc(alias = "ReadHeadCache")]
    fn read_head(&self, offset: i64, buffer: &mut [u8]) -> (usize, bool) {
        let mut is_cache_needed = self.block_offset(offset) != 0;
        let mut done = 0;
        while done < buffer.len() {
            let offset = offset + done as i64;
            let size = self
                .next_size(offset, buffer.len() - done)
                .min(self.block_size);
            let mut cache = SharedCache::new(self);
            if !cache.acquire_next_overlapped(offset, size as i64) {
                break;
            }
            cache.read(offset, &mut buffer[done..][..size]);
            done += size;
            is_cache_needed = false;
        }
        (done, is_cache_needed)
    }

    /// Like [`read_head`](Self::read_head) from the end. Returns the number of bytes that are left.
    #[doc(alias = "ReadTailCache")]
    fn read_tail(&self, offset: i64, buffer: &mut [u8]) -> (usize, bool) {
        let mut remaining_size = buffer.len();
        let mut is_cache_needed = self.block_offset(offset + remaining_size as i64) != 0;
        while remaining_size > 0 {
            let size = match self.block_offset(offset + remaining_size as i64) {
                0 => self.block_size,
                size => size,
            }
            .min(remaining_size);
            let start = remaining_size - size;
            let mut cache = SharedCache::new(self);
            if !cache.acquire_next_overlapped(offset + start as i64, size as i64) {
                break;
            }
            cache.read(offset + start as i64, &mut buffer[start..remaining_size]);
            remaining_size = start;
            is_cache_needed = false;
        }
        (remaining_size, is_cache_needed)
    }

    /// Reads all blocks of a range at once. Those at the ends go to caches if that is needed.
    fn bulk_read(
        &self,
        offset: i64,
        buffer: &mut [u8],
        is_head_needed: bool,
        is_tail_needed: bool,
    ) -> Result {
        let block_size = self.block_size as i64;
        let end = offset + buffer.len() as i64;
        let aligned_offset = self.align_down(offset);
        let aligned_end = self
            .align_down(end.saturating_add(block_size - 1))
            .min(self.base_size());
        let aligned_size = (aligned_end - aligned_offset) as usize;

        let is_direct = offset == aligned_offset && buffer.len() == aligned_size;
        let mut pooled_buffer = PooledBuffer::default();
        if !is_direct {
            pooled_buffer = PooledBuffer::new_large(aligned_size, 1);
            if pooled_buffer.len() < aligned_size {
                return Err(fs::ALLOCATION_POOLED_BUFFER_NOT_ENOUGH_SIZE);
            }
        }

        self.flush_and_invalidate(aligned_offset, aligned_size)?;

        let blocks = if is_direct {
            self.base.read(aligned_offset, buffer)?;
            &*buffer
        } else {
            let blocks = &mut pooled_buffer[..aligned_size];
            self.base.read(aligned_offset, blocks)?;
            buffer.copy_from_slice(&blocks[self.block_offset(offset)..][..buffer.len()]);
            &*blocks
        };

        if is_head_needed {
            self.prepare_allocation()?;
            SharedCache::new(self).fetch(aligned_offset, Some(blocks))?;
        }
        if is_tail_needed && (!is_head_needed || aligned_size > self.block_size) {
            if !is_head_needed {
                self.prepare_allocation()?;
            }
            let tail_offset = self.align_down(end);
            let tail = &blocks[(tail_offset - aligned_offset) as usize..];
            SharedCache::new(self).fetch(tail_offset, Some(tail))?;
        }
        if is_head_needed {
            self.control_dirtiness()?;
        }
        Ok(())
    }
}

impl<S: Storage> Storage for BufferedStorage<S> {
    /// Reads until the end of the storage. The rest of the buffer stays as it is.
    fn read(&self, mut offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let size = self.clamp_size(offset, buffer.len())?;
        let mut buffer = &mut buffer[..size];

        if self.bulk_read_enabled {
            let (done, is_head_needed) = self.read_head(offset, buffer);
            offset += done as i64;
            buffer = &mut buffer[done..];
            if buffer.is_empty() {
                return Ok(());
            }
            let (remaining_size, is_tail_needed) = self.read_tail(offset, buffer);
            buffer = &mut buffer[..remaining_size];
            if buffer.is_empty() {
                return Ok(());
            }
            if buffer.len() <= BULK_READ_SIZE_MAX {
                match self.bulk_read(offset, buffer, is_head_needed, is_tail_needed) {
                    // Without a large buffer the caches have to do.
                    Err(error) if error.code() == fs::ALLOCATION_POOLED_BUFFER_NOT_ENOUGH_SIZE => {}
                    result => return result,
                }
            }
        }

        while !buffer.is_empty() {
            let size = self.next_size(offset, buffer.len());
            let (part, rest) = buffer.split_at_mut(size);
            if size <= self.block_size {
                let mut cache = SharedCache::new(self);
                if !cache.acquire_next_overlapped(offset, size as i64) {
                    self.prepare_allocation()?;
                    cache.fetch(offset, None)?;
                    self.control_dirtiness()?;
                }
                cache.read(offset, part);
            } else {
                self.flush_and_invalidate(offset, size)?;
                self.base.read(offset, part)?;
            }
            offset += size as i64;
            buffer = rest;
        }
        Ok(())
    }

    /// Writes until the end of the storage and ignores the rest.
    fn write(&self, mut offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let size = self.clamp_size(offset, buffer.len())?;
        let mut buffer = &buffer[..size];

        while !buffer.is_empty() {
            let size = self.next_size(offset, buffer.len());
            let (part, rest) = buffer.split_at(size);
            if size <= self.block_size {
                let mut cache = SharedCache::new(self);
                if !cache.acquire_next_overlapped(offset, size as i64) {
                    self.prepare_allocation()?;
                    cache.fetch(offset, None)?;
                }
                cache.write(offset, part);
                enable_blocking_allocation();
                self.control_dirtiness()?;
            } else {
                self.flush_and_invalidate(offset, size)?;
                self.base.write(offset, part)?;
                enable_blocking_allocation();
            }
            offset += size as i64;
            buffer = rest;
        }
        Ok(())
    }

    fn flush(&self) -> Result {
        let mut cache = SharedCache::new(self);
        while cache.acquire_next_dirty() {
            cache.flush()?;
        }
        drop(cache);
        self.base.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        let old_size = self.base_size();
        if size >= 0 && size != old_size {
            // The block at the smaller end becomes longer or shorter, and those behind it go away.
            self.flush_and_invalidate(size.min(old_size), size.abs_diff(old_size) as usize)?;
        }
        self.base.set_size(size)?;
        let new_size = self.base.size()?;
        self.state.lock().base_size = new_size;
        Ok(())
    }

    fn size(&self) -> Result<i64> {
        Ok(self.base_size())
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        if operation == OperationId::INVALIDATE {
            self.invalidate_caches();
        }
        self.base
            .operate_range(output, operation, offset, size, input)
    }
}

impl<S> Drop for BufferedStorage<S> {
    fn drop(&mut self) {
        let state = self.state.lock();
        for (cache, entry) in self.caches.iter().zip(&state.entries) {
            if entry.has_buffer {
                self.buffer_manager
                    .deallocate_buffer(core::mem::take(&mut *cache.buffer.lock()));
            } else if let Some(handle) = entry.handle
                && let Some(buffer) = self.buffer_manager.acquire_cache(handle)
            {
                self.buffer_manager.deallocate_buffer(buffer);
            }
        }
    }
}

impl<S: fmt::Debug> fmt::Debug for BufferedStorage<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BufferedStorage")
            .field("base", &self.base)
            .field("block_size", &self.block_size)
            .field("buffer_count", &self.caches.len())
            .finish_non_exhaustive()
    }
}

/// A reference to one cache at a time, or to none. Several threads can use the same cache.
struct SharedCache<'a, S: Storage> {
    storage: &'a BufferedStorage<S>,
    index: Option<usize>,
    /// Where the search for blocks began.
    start: usize,
}

impl<'a, S: Storage> SharedCache<'a, S> {
    fn new(storage: &'a BufferedStorage<S>) -> Self {
        Self {
            storage,
            index: None,
            start: storage.state.lock().last_used,
        }
    }

    /// Takes the next cache with a part of a range.
    fn acquire_next_overlapped(&mut self, offset: i64, size: i64) -> bool {
        let count = self.storage.caches.len();
        let block_size = self.storage.block_size;
        let first = self.index.map_or(0, |index| {
            // The number of caches that the search is done with.
            (index + count - self.start) % count + 1
        });
        let start = self.start;
        let indices = (first..count).map(|i| (start + i) % count);
        self.acquire_first(indices, |entry, _| entry.hits(offset, size, block_size))
    }

    fn acquire_next_dirty(&mut self) -> bool {
        let first = self.index.map_or(0, |index| index + 1);
        self.acquire_first(first..self.storage.caches.len(), |_, cache| {
            cache.is_dirty.load(Relaxed)
        })
    }

    fn acquire_next_valid(&mut self) -> bool {
        let first = self.index.map_or(0, |index| index + 1);
        self.acquire_first(first..self.storage.caches.len(), |_, _| true)
    }

    /// Releases the cache and takes the first one that is valid, has its buffer and is wanted.
    fn acquire_first(
        &mut self,
        mut indices: impl Iterator<Item = usize>,
        is_wanted: impl Fn(&Entry, &Cache) -> bool,
    ) -> bool {
        let storage = self.storage;
        let mut state = storage.state.lock();
        self.release(&mut state);
        self.index = indices.find(|&index| {
            let entry = &state.entries[index];
            entry.is_valid()
                && is_wanted(entry, &storage.caches[index])
                && storage.acquire_buffer(&mut state, index)
        });
        if let Some(index) = self.index {
            state.add_reference(index);
        }
        self.index.is_some()
    }

    /// Loads the block around an offset into a cache and takes that. The block comes from `source`,
    /// which begins with it, or from the base storage.
    #[doc(alias("AcquireFetchableCache", "UniqueCache"))]
    fn fetch(&mut self, offset: i64, source: Option<&[u8]>) -> Result {
        let storage = self.storage;
        loop {
            let mut state = storage.state.lock();
            self.release(&mut state);
            let index = *state.unused.front().ok_or(fs::OUT_OF_RESOURCE)?;
            self.index = Some(index);
            if state.entries[index].is_valid() {
                storage.acquire_buffer(&mut state, index);
            }
            state.add_reference(index);

            // Changes to the old block may take long to write, and others can use it meanwhile.
            drop(state);
            storage.flush_cache(index)?;
            let mut state = storage.state.lock();
            let entry = &mut state.entries[index];
            if entry.reference_count != 1 || storage.caches[index].is_dirty.load(Relaxed) {
                continue;
            }

            // Nobody else can find the cache without this.
            entry.is_valid = false;
            entry.reference_count = 0;
            entry.offset = None;
            let has_buffer = entry.has_buffer;
            let base_size = state.base_size;
            drop(state);

            let result = storage.load(index, offset, base_size, has_buffer, source);
            let mut state = storage.state.lock();
            let entry = &mut state.entries[index];
            entry.reference_count = 1;
            entry.has_buffer = !storage.caches[index].buffer.lock().is_empty();
            entry.is_valid = result.is_ok();
            if result.is_ok() {
                entry.offset = Some(storage.align_down(offset));
            }
            return result;
        }
    }

    fn index(&self) -> usize {
        self.index.expect("there is a cache")
    }

    /// Returns the bytes of the block and where `offset` is in them.
    fn buffer(&self, offset: i64) -> (MutexGuard<'_, &'static mut [u8]>, usize) {
        let buffer = self.storage.caches[self.index()].buffer.lock();
        (buffer, self.storage.block_offset(offset))
    }

    fn read(&self, offset: i64, buffer: &mut [u8]) {
        let (block, start) = self.buffer(offset);
        buffer.copy_from_slice(&block[start..][..buffer.len()]);
    }

    fn write(&self, offset: i64, buffer: &[u8]) {
        let (mut block, start) = self.buffer(offset);
        block[start..][..buffer.len()].copy_from_slice(buffer);
        self.storage.caches[self.index()]
            .is_dirty
            .store(true, Relaxed);
    }

    fn flush(&self) -> Result {
        self.storage.flush_cache(self.index())
    }

    /// Forgets the block once nobody uses the cache.
    fn invalidate(&self) {
        self.storage.state.lock().entries[self.index()].is_valid = false;
    }

    fn release(&mut self, state: &mut State) {
        if let Some(index) = self.index.take() {
            self.storage.remove_reference(state, index);
        }
    }
}

impl<S: Storage> Drop for SharedCache<'_, S> {
    fn drop(&mut self) {
        let storage = self.storage;
        self.release(&mut storage.state.lock());
    }
}

impl State {
    #[doc(alias = "Unlink")]
    fn add_reference(&mut self, index: usize) {
        let entry = &mut self.entries[index];
        entry.reference_count += 1;
        if entry.reference_count == 1 {
            self.unused.retain(|&unused| unused != index);
            self.last_used = index;
        }
    }
}

impl<S: Storage> BufferedStorage<S> {
    #[doc(alias = "Link")]
    fn remove_reference(&self, state: &mut State, index: usize) {
        let cache = &self.caches[index];
        let entry = &mut state.entries[index];
        entry.reference_count -= 1;
        if entry.reference_count > 0 {
            return;
        }
        // Two threads can load the same block at the same time. The first one stays.
        if let Some(offset) = entry.offset {
            let block_size = self.block_size as i64;
            let is_known = state.unused.iter().any(|&unused| {
                let unused = &state.entries[unused];
                unused.is_valid() && unused.hits(offset, block_size, self.block_size)
            });
            state.entries[index].is_valid &= !is_known;
        }
        let entry = &mut state.entries[index];
        if entry.is_valid {
            state.unused.push_back(index);
        } else {
            state.unused.push_front(index);
            entry.offset = None;
            cache.is_dirty.store(false, Relaxed);
        }
        if entry.has_buffer && !cache.is_dirty.load(Relaxed) {
            let buffer = core::mem::take(&mut *cache.buffer.lock());
            entry.has_buffer = false;
            if entry.is_valid {
                let attribute = BufferAttribute::default();
                entry.handle = Some(self.buffer_manager.register_cache(buffer, attribute));
            } else {
                self.buffer_manager.deallocate_buffer(buffer);
            }
        }
    }

    /// Takes the buffer of a cache back from the buffer manager. The cache becomes invalid if it is
    /// gone.
    #[doc(alias = "TryAcquireCache")]
    fn acquire_buffer(&self, state: &mut State, index: usize) -> bool {
        let entry = &mut state.entries[index];
        if entry.has_buffer {
            return true;
        }
        let buffer = entry
            .handle
            .take()
            .and_then(|handle| self.buffer_manager.acquire_cache(handle));
        entry.is_valid = buffer.is_some();
        entry.has_buffer = buffer.is_some();
        if let Some(buffer) = buffer {
            *self.caches[index].buffer.lock() = buffer;
        }
        entry.is_valid
    }

    /// Writes the changes of a cache back. The caller has a reference to it.
    fn flush_cache(&self, index: usize) -> Result {
        let cache = &self.caches[index];
        let state = self.state.lock();
        let base_size = state.base_size;
        let offset = state.entries[index].offset;
        drop(state);

        let buffer = cache.buffer.lock();
        if let Some(offset) = offset
            && cache.is_dirty.load(Relaxed)
        {
            let size = self.size_of_block(offset, base_size);
            self.base.write(offset, &buffer[..size])?;
            cache.is_dirty.store(false, Relaxed);
            enable_blocking_allocation();
        }
        Ok(())
    }

    /// Returns the size of the block at `offset`, which is smaller at the end of the storage.
    fn size_of_block(&self, offset: i64, base_size: i64) -> usize {
        (base_size - offset).clamp(0, self.block_size as i64) as usize
    }

    /// Fills a cache that nobody else can find. See [`SharedCache::fetch`].
    fn load(
        &self,
        index: usize,
        offset: i64,
        base_size: i64,
        has_buffer: bool,
        source: Option<&[u8]>,
    ) -> Result {
        let mut buffer = self.caches[index].buffer.lock();
        if !has_buffer {
            *buffer = allocate_buffer(
                &*self.buffer_manager,
                self.block_size,
                BufferAttribute::default(),
            )?
            .into_inner();
        }
        let block_offset = self.align_down(offset);
        let block = &mut buffer[..self.size_of_block(block_offset, base_size)];
        match source {
            Some(source) => block.copy_from_slice(&source[..block.len()]),
            None => self.base.read(block_offset, block)?,
        }
        Ok(())
    }
}
