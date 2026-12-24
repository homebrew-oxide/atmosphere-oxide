// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A storage that caches blocks in the memory of a buffer manager.

use alloc::sync::Arc;
use core::fmt;
use core::mem;
use core::ops::Range;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_fs::{BufferAttribute, BufferManager, OperationId, Storage, try_buffer};
use ams_os::Mutex;
use ams_results::{Result, fs};

use crate::PooledBuffer;
use crate::block_cache::{Block, BlockCache, BlockRange, Taken};
use crate::buffers::{allocate_buffer, enable_blocking_allocation};
use crate::util::{align_down, align_up};

const BULK_READ_SIZE_MAX: i64 = 2 << 20;

/// What a [`BlockCacheBufferedStorage`] needs to know.
#[derive(Clone, Copy, Debug)]
pub struct BlockCacheSettings {
    /// The size of the storage. The data storage may end before it.
    pub data_size: i64,
    /// The size of a block, a power of two.
    #[doc(alias = "verification_block_size")]
    pub block_size: usize,
    pub max_cache_count: usize,
    pub buffer_level: i32,
    /// Whether whole blocks go around the cache if there are at least two of them.
    pub keeps_burst_mode: bool,
    pub is_writable: bool,
}

/// A storage that caches blocks, and writes them back later.
///
/// The data storage only sees offsets and sizes that are multiples of a block. After an error, all
/// accesses return it, as the content of the blocks is not known any more. Invalidation ends that for
/// corrupted data.
///
/// Upstream shares one recursive lock between all layers of a hierarchy. Here every storage has its
/// own lock, which it holds while it writes to the storage below.
pub struct BlockCacheBufferedStorage<S: Storage> {
    manager: Arc<dyn BufferManager>,
    data: S,
    data_size: i64,
    block_size: usize,
    attribute: BufferAttribute,
    keeps_burst_mode: AtomicBool,
    is_writable: bool,
    cache: Mutex<BlockCache>,
    last_result: Mutex<Result>,
}

/// What is left to read. The range of whole blocks around it goes from `start` to `end`.
struct Remaining<'a> {
    offset: i64,
    buffer: &'a mut [u8],
    start: i64,
    end: i64,
}

impl Remaining<'_> {
    fn skip(&mut self, size: usize) {
        self.buffer = &mut mem::take(&mut self.buffer)[size..];
        self.offset += size as i64;
    }
}

/// A block at one end of a range that was not in the cache.
struct Missing<'a> {
    block: Block<'a>,
    /// Whether the cache had no neighbors of the block either. Only then it gets the block.
    is_wanted: bool,
}

impl Missing<'_> {
    /// Returns whether the content of `range` can be read into the buffer of the block.
    fn can_hold(&self, range: &BlockRange) -> bool {
        self.is_wanted && self.block.range == *range
    }

    /// Fills the block if `data`, the content of `range`, has it.
    fn populate(&mut self, range: &BlockRange, data: &[u8]) {
        if self.is_wanted && range.contains_range(&self.block.range) {
            let start = (self.block.range.offset - range.offset) as usize;
            let size = self.block.range.size;
            self.block
                .data_mut()
                .copy_from_slice(&data[start..start + size]);
            self.block.is_cached = true;
        }
    }
}

impl<S: Storage> BlockCacheBufferedStorage<S> {
    #[doc(alias = "DefaultMaxCacheEntryCount")]
    pub const DEFAULT_MAX_CACHE_COUNT: usize = 24;

    /// # Panics
    ///
    /// Panics if the size of a block is not a power of two, if the size of the data is negative or does
    /// not fit into an `i64` as whole blocks, or if there are no cache entries.
    #[doc(alias = "Initialize")]
    pub fn new(
        data: S,
        manager: Arc<dyn BufferManager>,
        settings: &BlockCacheSettings,
    ) -> Result<Self> {
        assert!(settings.block_size.is_power_of_two());
        assert!(settings.data_size >= 0 && settings.max_cache_count > 0);
        assert!(align_up(settings.data_size, settings.block_size as i64) >= 0);
        Ok(Self {
            cache: Mutex::new(BlockCache::new(settings.max_cache_count)?),
            manager,
            data,
            data_size: settings.data_size,
            block_size: settings.block_size,
            attribute: BufferAttribute {
                level: settings.buffer_level,
            },
            keeps_burst_mode: AtomicBool::new(settings.keeps_burst_mode),
            is_writable: settings.is_writable,
            last_result: Mutex::new(Ok(())),
        })
    }

    #[doc(alias = "IsEnabledKeepBurstMode")]
    pub fn keeps_burst_mode(&self) -> bool {
        self.keeps_burst_mode.load(Relaxed)
    }

    #[doc(alias = "SetKeepBurstMode")]
    pub fn set_keep_burst_mode(&self, is_enabled: bool) {
        self.keeps_burst_mode.store(is_enabled, Relaxed);
    }

    fn last_result(&self) -> Result {
        *self.last_result.lock()
    }

    /// Remembers the first error, except when only memory was missing.
    #[doc(alias = "UpdateLastResult")]
    fn check<T>(&self, result: Result<T>) -> Result<T> {
        if let Err(error) = &result
            && error.code() != fs::BUFFER_ALLOCATION_FAILED
        {
            let mut last_result = self.last_result.lock();
            if last_result.is_ok() {
                *last_result = Err(*error);
            }
        }
        result
    }

    /// Returns the offset behind `size` bytes, or the end of the storage if that is before it.
    fn end_of(&self, offset: i64, size: usize) -> i64 {
        offset
            .saturating_add_unsigned(size as u64)
            .min(self.data_size)
    }

    fn block_start(&self, offset: i64) -> i64 {
        align_down(offset, self.block_size as i64)
    }

    fn block_end(&self, offset: i64) -> i64 {
        align_up(offset, self.block_size as i64)
    }

    /// Takes the block at `offset` out of the cache, or makes one of up to `ideal_size` bytes.
    #[doc(alias = "GetAssociateBuffer")]
    fn take_block(&self, offset: i64, ideal_size: usize) -> Result<Block<'_>> {
        let mut cache = self.cache.lock();
        let mut size = ideal_size;
        let mut found = None;
        for (index, range) in cache.ranges() {
            if range.contains(offset) {
                found = Some(index);
                break;
            }
            if range.offset > offset {
                size = size.min((range.offset - offset) as usize);
            }
        }
        if let Some(index) = found {
            match cache.take(&*self.manager, index) {
                Taken::Block(block) => return Ok(block),
                Taken::Lost(range) => size = (range.end() - offset) as usize,
            }
        }

        if self.manager.total_allocatable_size() < self.manager.total_size() / 8 {
            self.flush_range(&mut cache, 0, i64::MAX, false)?;
        }
        let size = size.min(self.block_size * 2);
        let buffer = allocate_buffer(&*self.manager, size, self.attribute)?;
        Ok(Block::new(BlockRange { offset, size }, buffer))
    }

    /// Puts a block to the cache, and returns its place if it is there.
    #[doc(alias = "StoreOrDestroyBuffer")]
    fn store_block(&self, block: Block<'_>) -> Result<Option<usize>> {
        let mut cache = self.cache.lock();
        if block.is_write_back {
            self.control_dirtiness(&mut cache)?;
        }
        let index = match cache.free_index() {
            Ok(index) => index,
            Err(oldest) => {
                self.flush_block(&mut cache, oldest, true)?;
                oldest
            }
        };
        let is_stored = cache.store(index, block, self.attribute);
        Ok(is_stored.then_some(index))
    }

    #[doc(alias = "FlushCacheEntry")]
    fn flush_block(&self, cache: &mut BlockCache, index: usize, invalidate: bool) -> Result {
        // A block that nobody needs must not push others out of the buffer manager.
        let attribute = (!invalidate).then_some(self.attribute);
        cache.write_back(&*self.manager, index, attribute, |offset, data| {
            self.last_result()?;
            self.data.write(offset, data)
        })
    }

    /// Writes back all blocks of a range, and returns the first error.
    #[doc(alias("FlushRangeCacheEntries", "FlushAllCacheEntries"))]
    #[doc(alias = "InvalidateAllCacheEntries")]
    fn flush_range(
        &self,
        cache: &mut BlockCache,
        offset: i64,
        size: i64,
        invalidate: bool,
    ) -> Result {
        let end = offset.saturating_add(size);
        let mut result = Ok(());
        for index in 0..cache.max_count() {
            let range = cache.range(index);
            if range.is_some_and(|range| range.offset < end && offset < range.end()) {
                result = result.and(self.flush_block(cache, index, invalidate));
            }
        }
        result
    }

    /// Writes back up to two blocks if the buffer manager has little memory.
    fn control_dirtiness(&self, cache: &mut BlockCache) -> Result {
        if self.manager.total_allocatable_size() >= self.manager.total_size() / 4 {
            return Ok(());
        }
        for _ in 0..2 {
            let Some(index) = cache.oldest_write_back() else {
                break;
            };
            self.flush_block(cache, index, false)?;
        }
        Ok(())
    }

    /// Reads blocks from the cache as long as it has the next one. Returns the first other block, or
    /// nothing at the end of the range.
    fn read_head_cache(&self, remaining: &mut Remaining<'_>) -> Result<Option<Missing<'_>>> {
        let mut is_wanted = true;
        while remaining.start < remaining.end {
            let block = self.check(self.take_block(remaining.start, self.block_size))?;
            if !block.is_cached {
                return Ok(Some(Missing { block, is_wanted }));
            }
            is_wanted = false;
            let size = block.copy_to(remaining.offset, remaining.buffer);
            remaining.skip(size);
            remaining.start = block.range.end();
            self.check(self.store_block(block))?;
        }
        Ok(None)
    }

    /// Like [`read_head_cache`](Self::read_head_cache), from the end on.
    fn read_tail_cache(&self, remaining: &mut Remaining<'_>) -> Result<Option<Missing<'_>>> {
        let mut is_wanted = true;
        while remaining.start < remaining.end {
            let offset = remaining.end - self.block_size as i64;
            let block = self.check(self.take_block(offset, self.block_size))?;
            if !block.is_cached {
                return Ok(Some(Missing { block, is_wanted }));
            }
            is_wanted = false;
            let start = block.range.offset.max(remaining.offset);
            let (rest, output) =
                mem::take(&mut remaining.buffer).split_at_mut((start - remaining.offset) as usize);
            block.copy_to(start, output);
            remaining.buffer = rest;
            remaining.end = block.range.offset;
            self.check(self.store_block(block))?;
        }
        Ok(None)
    }

    /// Reads the whole range at once, and gives the blocks at its ends to the cache.
    ///
    /// # Errors
    ///
    /// [`ALLOCATION_POOLED_BUFFER_NOT_ENOUGH_SIZE`](fs::ALLOCATION_POOLED_BUFFER_NOT_ENOUGH_SIZE) if
    /// the pool has no buffer for the range.
    fn bulk_read(
        &self,
        offset: i64,
        output: &mut [u8],
        mut head: Missing<'_>,
        mut tail: Missing<'_>,
    ) -> Result {
        let start = self.block_start(offset);
        let end = self.block_end(offset + output.len() as i64);
        let range = BlockRange {
            offset: start,
            size: (end - start) as usize,
        };
        self.check(self.flush_range(&mut self.cache.lock(), start, end - start, false))?;

        let position = (offset - start) as usize;
        let output_range = position..position + output.len();
        if output.len() == range.size {
            self.data.read(start, output)?;
            tail.populate(&range, output);
            head.populate(&range, output);
        } else if tail.can_hold(&range) {
            let data = tail.block.data_mut();
            self.data.read(start, data)?;
            output.copy_from_slice(&data[output_range]);
            head.populate(&range, data);
            tail.block.is_cached = true;
        } else if head.can_hold(&range) {
            let data = head.block.data_mut();
            self.data.read(start, data)?;
            output.copy_from_slice(&data[output_range]);
            tail.populate(&range, data);
            head.block.is_cached = true;
        } else {
            let mut buffer = PooledBuffer::new_large(range.size, 1);
            let Some(data) = buffer.get_mut(..range.size) else {
                return Err(fs::ALLOCATION_POOLED_BUFFER_NOT_ENOUGH_SIZE);
            };
            self.data.read(start, data)?;
            output.copy_from_slice(&data[output_range]);
            tail.populate(&range, data);
            head.populate(&range, data);
        }

        let (mut head, mut tail) = (head.block, tail.block);
        if head.is_cached && tail.is_cached {
            if tail.range.contains_range(&head.range) {
                head.is_cached = false;
            } else if head.range.contains_range(&tail.range) {
                tail.is_cached = false;
            }
        }
        for block in [tail, head] {
            if block.is_cached {
                self.check(self.store_block(block))?;
            }
        }
        Ok(())
    }

    /// Writes back everything that is in the cache.
    pub fn commit(&self) -> Result {
        self.last_result()?;
        self.check(self.flush_range(&mut self.cache.lock(), 0, i64::MAX, false))
    }

    /// Drops everything that is in the cache.
    #[doc(alias = "OnRollback")]
    pub fn rollback(&self) -> Result {
        self.last_result()?;
        self.cache.lock().clear(&*self.manager);
        Ok(())
    }

    fn check_storage_offset(&self, offset: i64) -> Result<i64> {
        self.last_result()?;
        let storage_size = self.check(self.data.size())?;
        match (0..storage_size).contains(&offset) {
            true => Ok(storage_size),
            false => Err(fs::INVALID_OFFSET),
        }
    }

    /// Fills a part of one block with zeros.
    fn fill_zero_in_block(&self, start: i64, range: Range<usize>) -> Result {
        let mut block = try_buffer(
            self.block_size,
            fs::ALLOCATION_MEMORY_FAILED_IN_BLOCK_CACHE_BUFFERED_STORAGE_B,
        )?;
        self.check(self.data.read(start, &mut block))?;
        block[range].fill(0);
        self.check(self.data.write(start, &block))?;
        enable_blocking_allocation();
        Ok(())
    }

    fn fill_zero(&self, offset: i64, size: i64) -> Result {
        let storage_size = self.check_storage_offset(offset)?;
        if size < 0 {
            return Err(fs::INVALID_SIZE);
        }
        let block_size = self.block_size as i64;
        let range_end = offset.saturating_add(size);
        let mut start = self.block_start(offset);
        let mut end = self.block_end(range_end.min(storage_size));
        self.check(self.flush_range(&mut self.cache.lock(), offset, size, true))?;

        if start < offset {
            let clear_end = (range_end - start).min(block_size);
            self.fill_zero_in_block(start, (offset - start) as usize..clear_end as usize)?;
            start += block_size;
        }
        if start < range_end && range_end < end {
            let last = end - block_size;
            self.fill_zero_in_block(last, 0..(range_end - last) as usize)?;
            end = last;
        }
        if start >= end {
            return Ok(());
        }
        let operation = OperationId::FILL_ZERO;
        self.check(
            self.data
                .operate_range(&mut [], operation, start, end - start, &[]),
        )?;
        enable_blocking_allocation();
        Ok(())
    }

    fn destroy_signature(&self, offset: i64, size: i64) -> Result {
        let storage_size = self.check_storage_offset(offset)?;
        let start = self.block_end(offset);
        let end = self.block_start(offset.saturating_add(size).min(storage_size));
        self.check(self.flush_range(&mut self.cache.lock(), offset, size, true))?;
        if start >= end {
            return Ok(());
        }
        let operation = OperationId::DESTROY_SIGNATURE;
        self.check(
            self.data
                .operate_range(&mut [], operation, start, end - start, &[]),
        )?;
        enable_blocking_allocation();
        Ok(())
    }

    fn invalidate_all(&self) -> Result {
        self.cache.lock().clear(&*self.manager);
        self.data.invalidate(0, i64::MAX)?;
        let mut last_result = self.last_result.lock();
        let is_corrupted = |error| fs::INTEGRITY_VERIFICATION_STORAGE_CORRUPTED.contains(error);
        if last_result.is_err_and(is_corrupted) {
            *last_result = Ok(());
        }
        Ok(())
    }
}

impl<S: Storage> Drop for BlockCacheBufferedStorage<S> {
    #[doc(alias = "Finalize")]
    fn drop(&mut self) {
        let mut cache = self.cache.lock();
        // Nobody can get the error any more.
        let _ = self.flush_range(&mut cache, 0, i64::MAX, true);
        cache.clear(&*self.manager);
    }
}

impl<S: Storage> fmt::Debug for BlockCacheBufferedStorage<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BlockCacheBufferedStorage")
            .field("data_size", &self.data_size)
            .field("block_size", &self.block_size)
            .field("attribute", &self.attribute)
            .field("is_writable", &self.is_writable)
            .field("last_result", &self.last_result)
            .finish_non_exhaustive()
    }
}

impl<S: Storage> Storage for BlockCacheBufferedStorage<S> {
    /// Reads up to the end of the storage. What is behind it in the buffer stays as it was.
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.last_result()?;
        if buffer.is_empty() {
            return Ok(());
        }
        if !(0..self.data_size).contains(&offset) {
            return Err(fs::INVALID_OFFSET);
        }
        let end = self.end_of(offset, buffer.len());
        let mut remaining = Remaining {
            offset,
            buffer: &mut buffer[..(end - offset) as usize],
            start: self.block_start(offset),
            end: self.block_end(end),
        };
        let is_bulk_read = (remaining.start != offset || remaining.end != end)
            && remaining.end - remaining.start <= BULK_READ_SIZE_MAX;

        let Some(head) = self.read_head_cache(&mut remaining)? else {
            return Ok(());
        };
        let Some(tail) = self.read_tail_cache(&mut remaining)? else {
            return Ok(());
        };
        if is_bulk_read {
            match self.bulk_read(remaining.offset, remaining.buffer, head, tail) {
                Err(error) if error.code() == fs::ALLOCATION_POOLED_BUFFER_NOT_ENOUGH_SIZE => {}
                result => return result,
            }
        } else {
            drop((head, tail));
        }

        while remaining.start < remaining.end {
            let size = align_down(remaining.buffer.len() as i64, self.block_size as i64) as usize;
            if self.keeps_burst_mode()
                && remaining.offset == remaining.start
                && self.block_size * 2 <= size
            {
                let offset = remaining.offset;
                let mut cache = self.cache.lock();
                self.check(self.flush_range(&mut cache, offset, size as i64, false))?;
                drop(cache);
                self.check(self.data.read(offset, &mut remaining.buffer[..size]))?;
                remaining.skip(size);
                remaining.start += size as i64;
                continue;
            }

            let ideal_size = (remaining.end - remaining.start) as usize;
            let mut block = self.check(self.take_block(remaining.start, ideal_size))?;
            if !block.is_cached {
                self.check(self.data.read(block.range.offset, block.data_mut()))?;
                block.is_cached = true;
            }
            let size = block.copy_to(remaining.offset, remaining.buffer);
            remaining.skip(size);
            remaining.start = block.range.end();
            self.check(self.store_block(block))?;
        }
        Ok(())
    }

    /// Writes up to the end of the storage.
    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.last_result()?;
        if buffer.is_empty() {
            return Ok(());
        }
        if !(0..self.data_size).contains(&offset) {
            return Err(fs::INVALID_OFFSET);
        }
        let data_end = self.end_of(offset, buffer.len());
        let mut buffer = &buffer[..(data_end - offset) as usize];
        let mut offset = offset;
        let mut start = self.block_start(offset);
        let end = self.block_end(data_end);
        while start < end {
            let burst_size = |offset: i64, start: i64, buffer: &[u8]| {
                let size = align_down(buffer.len() as i64, self.block_size as i64) as usize;
                let is_burst = self.keeps_burst_mode() && offset == start;
                (is_burst && self.block_size * 2 <= size).then_some(size)
            };
            if let Some(size) = burst_size(offset, start, buffer) {
                let data;
                (data, buffer) = buffer.split_at(size);
                let mut cache = self.cache.lock();
                self.check(self.flush_range(&mut cache, offset, size as i64, true))?;
                drop(cache);
                self.check(self.data.write(offset, data))?;
                enable_blocking_allocation();
                offset += size as i64;
                start += size as i64;
                continue;
            }

            let mut block = self.check(self.take_block(start, (end - start) as usize))?;
            let range = block.range;
            if !block.is_cached && (offset != range.offset || data_end < range.end()) {
                self.check(self.data.read(range.offset, block.data_mut()))?;
            }
            block.is_cached = true;
            let output = &mut block.data_mut()[(offset - range.offset) as usize..];
            let data;
            (data, buffer) = buffer.split_at(output.len().min(buffer.len()));
            output[..data.len()].copy_from_slice(data);
            offset += data.len() as i64;
            block.is_write_back = true;
            enable_blocking_allocation();

            let index = self.check(self.store_block(block))?;
            start = range.end();
            if let Some(index) = index
                && burst_size(offset, start, buffer).is_some()
            {
                self.check(self.flush_block(&mut self.cache.lock(), index, false))?;
            }
        }
        self.last_result()
    }

    fn flush(&self) -> Result {
        self.commit()?;
        self.check(self.data.flush())?;
        enable_blocking_allocation();
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_BLOCK_CACHE_BUFFERED_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        Ok(self.data_size)
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        _input: &[u8],
    ) -> Result {
        match operation {
            OperationId::FILL_ZERO => self.fill_zero(offset, size),
            OperationId::DESTROY_SIGNATURE => self.destroy_signature(offset, size),
            OperationId::INVALIDATE => match self.is_writable {
                true => {
                    Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_WRITABLE_BLOCK_CACHE_BUFFERED_STORAGE)
                }
                false => self.invalidate_all(),
            },
            OperationId::QUERY_RANGE => {
                let size = size.min(self.data_size.saturating_sub(offset));
                let start = self.block_start(offset);
                let size = self
                    .block_end(offset.saturating_add(size))
                    .wrapping_sub(start);
                self.check(self.data.operate_range(output, operation, start, size, &[]))
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_BLOCK_CACHE_BUFFERED_STORAGE),
        }
    }
}
