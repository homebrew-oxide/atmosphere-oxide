// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A storage with compressed parts.

use alloc::sync::Arc;
use core::{fmt, mem};

use ams_fs::{
    BufferAttribute, BufferManager, OperationId, QueryRangeInfo, Storage, check_access_range,
};
use ams_os::Mutex;
use ams_results::{Result, fs};
use bytemuck::{Pod, Zeroable};

use crate::PooledBuffer;
use crate::asynchronous_access::{AsynchronousAccessSplitter, DefaultAsynchronousAccessSplitter};
use crate::block_cache::{Block, BlockCache, BlockRange, Taken};
use crate::bucket_tree::{BucketTree, Entry, Offsets, Visitor};
use crate::buffers::allocate_buffer;
use crate::compression::{COMPRESSION_BLOCK_ALIGNMENT, CompressionType};
use crate::thread_priority::ScopedThreadPriorityChanger;
use crate::util::{align_down, align_up, is_aligned};

/// Tells where the data of a range is, and how it is compressed.
#[doc(alias = "CompressedStorage::Entry")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CompressedEntry {
    #[doc(alias = "virt_offset")]
    pub virtual_offset: i64,
    #[doc(alias = "phys_offset")]
    pub physical_offset: i64,
    pub compression_type: CompressionType,
    pub reserved: [u8; 3],
    #[doc(alias = "phys_size")]
    pub physical_size: i32,
}

const _: () = assert!(size_of::<CompressedEntry>() == 0x18);

impl Entry for CompressedEntry {
    fn virtual_offset(&self) -> i64 {
        self.virtual_offset
    }
}

/// The sizes that a [`CompressedStorage`] works with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompressedStorageSettings {
    /// The largest size of compressed data.
    pub block_size_max: usize,
    /// How much is read at once, unless the data can go to its destination directly.
    pub continuous_reading_size_max: usize,
    /// The size of the parts that the cache keeps, a power of two.
    #[doc(alias = "cache_size_0")]
    pub cache_block_size: usize,
    /// The cache only gets blocks whose compressed data is larger.
    #[doc(alias = "cache_size_1")]
    pub cache_physical_size_min: usize,
    pub max_cache_count: usize,
}

/// The part of an entry that an access needs.
#[derive(Clone, Copy, Debug)]
struct Access {
    entry: CompressedEntry,
    /// The size of the whole range of the entry.
    entry_size: i64,
    /// Where the part begins in the range of the entry.
    data_offset: i64,
    size: i64,
}

impl Access {
    /// Returns what to read from the data storage.
    fn physical_range(&self) -> (i64, i64) {
        let entry = &self.entry;
        match entry.compression_type.is_randomly_accessible() {
            // An access behind the end of the data storage fails there.
            true => (
                entry.physical_offset.saturating_add(self.data_offset),
                self.size,
            ),
            false => (entry.physical_offset, i64::from(entry.physical_size)),
        }
    }
}

/// The parts of a range, one for every entry.
struct Accesses<'a, T, D> {
    data: &'a D,
    offsets: Offsets,
    visitor: Visitor<'a, CompressedEntry, T>,
    offset: i64,
    end_offset: i64,
}

impl<T: Storage, D: Storage> Accesses<'_, T, D> {
    fn next(&mut self) -> Result<Option<Access>> {
        if self.offset >= self.end_offset {
            return Ok(None);
        }
        let entry = *self.visitor.entry();
        if entry.virtual_offset > self.offset {
            return Err(fs::UNEXPECTED_IN_COMPRESSED_STORAGE_A);
        }
        let next_offset = if self.visitor.can_move_next() {
            self.visitor.move_next()?;
            let next_offset = self.visitor.entry().virtual_offset;
            if !self.offsets.contains(next_offset) {
                return Err(fs::UNEXPECTED_IN_COMPRESSED_STORAGE_A);
            }
            next_offset
        } else {
            self.offsets.end
        };
        if self.offset >= next_offset {
            return Err(fs::UNEXPECTED_IN_COMPRESSED_STORAGE_A);
        }

        let storage_size = self.data.size()?;
        let physical_size = match entry.compression_type {
            CompressionType::NONE => 0,
            _ => i64::from(entry.physical_size),
        };
        check_access_range(entry.physical_offset, physical_size, storage_size)
            .map_err(|_| fs::UNEXPECTED_IN_COMPRESSED_STORAGE_C)?;
        if entry.compression_type.is_block_alignment_required()
            && !is_aligned(entry.physical_offset, COMPRESSION_BLOCK_ALIGNMENT)
        {
            return Err(fs::UNEXPECTED_IN_COMPRESSED_STORAGE_A);
        }

        let access = Access {
            entry,
            entry_size: next_offset - entry.virtual_offset,
            data_offset: self.offset - entry.virtual_offset,
            size: (self.end_offset - self.offset).min(next_offset - self.offset),
        };
        self.offset += access.size;
        Ok(Some(access))
    }
}

/// How many entries one read of the data storage can have.
#[doc(alias = "EntriesCountMax")]
const PENDING_COUNT_MAX: usize = 0x80;

/// An entry whose data is read together with others.
#[derive(Clone, Copy)]
struct PendingEntry {
    compression_type: CompressionType,
    gap_from_previous: usize,
    physical_size: usize,
    virtual_size: usize,
}

/// Entries whose data is in one part of the data storage.
struct PendingRead {
    entries: [PendingEntry; PENDING_COUNT_MAX],
    count: usize,
    needs_buffer: bool,
    offset: i64,
    size: i64,
}

impl PendingRead {
    const fn new() -> Self {
        let entry = PendingEntry {
            compression_type: CompressionType::NONE,
            gap_from_previous: 0,
            physical_size: 0,
            virtual_size: 0,
        };
        Self {
            entries: [entry; PENDING_COUNT_MAX],
            count: 0,
            needs_buffer: false,
            offset: 0,
            size: 0,
        }
    }

    fn push(&mut self, entry: PendingEntry) {
        self.entries[self.count] = entry;
        self.count += 1;
    }
}

/// Fills the buffer of a [`Sink`].
type Fill<'a> = dyn FnMut(&mut [u8]) -> Result + 'a;

/// Gets the size of the next part of a read, and calls the other function with a buffer of that size.
type Sink<'a> = dyn FnMut(usize, &mut Fill<'_>) -> Result + 'a;

/// Returns whether data at `offset` belongs to one read with data that ends at `end`.
fn is_adjacent(end: i64, offset: i64) -> bool {
    end <= offset && offset <= align_up(end, COMPRESSION_BLOCK_ALIGNMENT)
}

/// The storage without a cache.
struct Core<T, D> {
    table: BucketTree<CompressedEntry, T>,
    data: D,
    block_size_max: usize,
    continuous_reading_size_max: i64,
}

impl<T: Storage, D: Storage> Core<T, D> {
    /// Returns the parts of a range that is not empty.
    #[doc(alias = "OperatePerEntry")]
    fn accesses(&self, offset: i64, size: i64) -> Result<Accesses<'_, T, D>> {
        let error = fs::UNEXPECTED_IN_COMPRESSED_STORAGE_A;
        let (offsets, visitor) = self.table.find_range(offset, size, error)?;
        Ok(Accesses {
            data: &self.data,
            offsets,
            visitor,
            offset,
            end_offset: offset + size,
        })
    }

    /// Calls a function for every part of the data storage that belongs to a range.
    #[doc(alias = "OperateRange")]
    fn for_each_physical_range(
        &self,
        offset: i64,
        size: i64,
        mut f: impl FnMut(i64, i64) -> Result,
    ) -> Result {
        let mut accesses = self.accesses(offset, size)?;
        let mut required_offset = 0i64;
        let mut required_size = 0i64;
        while let Some(access) = accesses.next()? {
            let (physical_offset, physical_size) = access.physical_range();
            let required_end = required_offset.saturating_add(required_size);
            if required_size > 0 && !is_adjacent(required_end, physical_offset) {
                f(required_offset, required_size)?;
                required_size = 0;
            }
            if !access
                .entry
                .compression_type
                .is_data_storage_access_required()
            {
                continue;
            }
            if required_size > 0 {
                let gap = physical_offset - required_end;
                required_size = required_size
                    .saturating_add(gap)
                    .saturating_add(physical_size);
            } else {
                required_offset = physical_offset;
                required_size = physical_size;
            }
        }
        match required_size > 0 {
            true => f(required_offset, required_size),
            false => Ok(()),
        }
    }

    #[doc(alias = "QueryAppropriateOffsetForAsynchronousAccess")]
    fn query_appropriate_offset(
        &self,
        offset: i64,
        access_size: i64,
        alignment: i64,
    ) -> Result<i64> {
        let offsets = self.table.offsets()?;
        if !offsets.contains_range(offset, 1) {
            return Err(fs::OUT_OF_RANGE);
        }
        let mut accesses = self.accesses(offset, offsets.end - offset)?;
        let mut required_size = 0i64;
        let mut required_end = 0i64;
        let mut appropriate_offset = offset;
        while let Some(access) = accesses.next()? {
            let compression_type = access.entry.compression_type;
            if !compression_type.is_data_storage_access_required() {
                appropriate_offset += access.size;
                continue;
            }
            let (physical_offset, physical_size) = access.physical_range();
            if required_size > 0 && is_adjacent(required_end, physical_offset) {
                let gap = physical_offset - required_end;
                if required_size + gap > access_size {
                    break;
                }
                required_size += gap;
            }
            if physical_size.saturating_add(required_size) <= access_size {
                required_size += physical_size;
                required_end = physical_offset.saturating_add(physical_size);
                appropriate_offset += access.size;
                continue;
            }

            if compression_type.is_block_alignment_required() {
                // One access has at least one block.
                if appropriate_offset == offset {
                    appropriate_offset += access.size;
                }
            } else {
                let end = DefaultAsynchronousAccessSplitter.query_appropriate_offset(
                    physical_offset,
                    access_size - required_size,
                    alignment,
                )?;
                appropriate_offset += (end - physical_offset).max(0);
            }
            break;
        }
        Ok(appropriate_offset)
    }

    /// Reads a range that begins and ends with whole compressed blocks.
    fn read(&self, offset: i64, size: i64, sink: &mut Sink<'_>) -> Result {
        let mut accesses = self.accesses(offset, size)?;
        let mut pending = PendingRead::new();
        let mut previous: Option<CompressedEntry> = None;
        while let Some(access) = accesses.next()? {
            let entry = access.entry;
            let (physical_offset, physical_size) = access.physical_range();
            let pending_end = pending.offset.saturating_add(pending.size);
            if pending.size > 0 {
                let size = (physical_offset - pending_end)
                    .saturating_add(physical_size)
                    .saturating_add(pending.size);
                if !is_adjacent(pending_end, physical_offset)
                    || size > self.continuous_reading_size_max
                    || pending.count == PENDING_COUNT_MAX
                {
                    self.read_pending(&pending, sink)?;
                    pending = PendingRead::new();
                    previous = None;
                }
            }

            // Data that is one piece in both storages goes to its destination directly.
            let is_continuous = previous.is_none_or(|previous| {
                entry.virtual_offset - previous.virtual_offset
                    == entry.physical_offset - previous.physical_offset
            });
            if entry.compression_type != CompressionType::NONE || !is_continuous {
                pending.needs_buffer = true;
            }

            if entry.compression_type.is_data_storage_access_required() {
                if entry.compression_type != CompressionType::NONE {
                    if access.data_offset != 0 {
                        return Err(fs::INVALID_OFFSET);
                    }
                    if access.entry_size != access.size {
                        return Err(fs::INVALID_SIZE);
                    }
                    if !(1..=self.block_size_max as i64).contains(&physical_size) {
                        return Err(fs::UNEXPECTED_IN_COMPRESSED_STORAGE_D);
                    }
                }
                let mut gap = 0;
                if pending.size > 0 {
                    gap = physical_offset - pending_end;
                } else {
                    pending.offset = physical_offset;
                }
                pending.size += gap + physical_size;
                pending.push(PendingEntry {
                    compression_type: entry.compression_type,
                    gap_from_previous: gap as usize,
                    physical_size: physical_size as usize,
                    virtual_size: access.size as usize,
                });
            } else if pending.count != 0 {
                if entry.physical_size == 0 {
                    return Err(fs::UNEXPECTED_IN_COMPRESSED_STORAGE_D);
                }
                pending.push(PendingEntry {
                    compression_type: CompressionType::ZEROS,
                    gap_from_previous: 0,
                    physical_size: 0,
                    virtual_size: access.size as usize,
                });
            } else {
                sink(access.size as usize, &mut |output| {
                    output.fill(0);
                    Ok(())
                })?;
            }
            previous = Some(entry);
        }
        match pending.size != 0 {
            true => self.read_pending(&pending, sink),
            false => Ok(()),
        }
    }

    #[doc(alias = "PerformRequiredRead")]
    fn read_pending(&self, pending: &PendingRead, sink: &mut Sink<'_>) -> Result {
        let mut entries = &pending.entries[..pending.count];
        let mut offset = pending.offset;
        let total_size = pending.size as usize;
        if !pending.needs_buffer {
            return sink(total_size, &mut |output| self.data.read(offset, output));
        }

        let mut buffer = match total_size <= PooledBuffer::MAX_SIZE {
            true => PooledBuffer::new(total_size, self.block_size_max),
            false => PooledBuffer::new_large(total_size, self.block_size_max),
        };
        // Upstream skips an entry whenever the buffer does not have all of them.
        while let Some(first) = entries.first() {
            offset += first.gap_from_previous as i64;
            if first.physical_size > buffer.len() {
                // Compressed data always fits.
                sink(first.virtual_size, &mut |output| {
                    self.data.read(offset, output)
                })?;
                offset += first.physical_size as i64;
                entries = &entries[1..];
                continue;
            }

            let mut size = first.physical_size;
            let mut count = 1;
            for entry in &entries[1..] {
                let end = size + entry.gap_from_previous + entry.physical_size;
                if end > buffer.len() {
                    break;
                }
                size = end;
                count += 1;
            }
            self.data.read(offset, &mut buffer[..size])?;
            offset += size as i64;

            let _priority = ScopedThreadPriorityChanger::relative(1);
            let (batch, rest) = entries.split_at(count);
            let mut position = 0;
            for (index, entry) in batch.iter().enumerate() {
                if index > 0 {
                    position += entry.gap_from_previous;
                }
                let input = &buffer[position..position + entry.physical_size];
                position += entry.physical_size;
                sink(entry.virtual_size, &mut |output| {
                    match entry.compression_type {
                        CompressionType::NONE => output.copy_from_slice(input),
                        CompressionType::ZEROS => output.fill(0),
                        compression_type => compression_type.decompress(output, input)?,
                    }
                    Ok(())
                })?;
            }
            entries = rest;
        }
        Ok(())
    }
}

/// The range of the entry at one end of a read.
#[doc(alias = "CompressedStorage::CacheManager::AccessRange")]
#[derive(Clone, Copy, Debug)]
struct EntryRange {
    offset: i64,
    size: i64,
    physical_size: i32,
    /// Whether the entry can only be read as a whole.
    is_block_alignment_required: bool,
}

impl EntryRange {
    /// Makes a range for a read that has nothing left at this end.
    const fn empty(offset: i64) -> Self {
        Self {
            offset,
            size: 0,
            physical_size: 0,
            is_block_alignment_required: true,
        }
    }

    const fn end(&self) -> i64 {
        self.offset + self.size
    }

    const fn contains(&self, offset: i64) -> bool {
        self.offset <= offset && offset < self.end()
    }
}

/// A storage with parts that are compressed or only have zeros.
///
/// Compressed blocks can only be read as a whole. So the blocks at both ends of a read go to a cache.
///
/// `T` is the storage of the table, `D` has the data.
pub struct CompressedStorage<T, D> {
    core: Core<T, D>,
    storage_size: i64,
    manager: Arc<dyn BufferManager>,
    cache: Mutex<BlockCache>,
    cache_block_size: usize,
    cache_physical_size_min: usize,
}

impl<T, D> CompressedStorage<T, D> {
    pub const NODE_SIZE: usize = 16 << 10;
    const CACHE_ATTRIBUTE: BufferAttribute = BufferAttribute { level: 0x20 };
}

impl<T: Storage, D: Storage> CompressedStorage<T, D> {
    /// # Panics
    ///
    /// Panics if the size of the parts in the cache is not a power of two, or if the largest block does
    /// not fit into a buffer of the pool or into one read.
    #[doc(alias = "Initialize")]
    pub fn new(
        table: BucketTree<CompressedEntry, T>,
        data: D,
        manager: Arc<dyn BufferManager>,
        settings: &CompressedStorageSettings,
    ) -> Result<Self> {
        assert!(settings.cache_block_size.is_power_of_two());
        assert!((1..=PooledBuffer::MAX_SIZE).contains(&settings.block_size_max));
        assert!(settings.block_size_max <= settings.continuous_reading_size_max);
        Ok(Self {
            storage_size: table.offsets()?.end,
            core: Core {
                table,
                data,
                block_size_max: settings.block_size_max,
                continuous_reading_size_max: settings.continuous_reading_size_max as i64,
            },
            manager,
            cache: Mutex::new(BlockCache::new(settings.max_cache_count)?),
            cache_block_size: settings.cache_block_size,
            cache_physical_size_min: settings.cache_physical_size_min,
        })
    }

    #[doc(alias("GetDataStorage", "GetDataStorageSize"))]
    pub const fn data_storage(&self) -> &D {
        &self.core.data
    }

    #[doc(alias = "GetEntryTable")]
    pub const fn table(&self) -> &BucketTree<CompressedEntry, T> {
        &self.core.table
    }

    /// Copies the entries of a range to `output`, and returns how many there are.
    ///
    /// If the output is empty, this only counts them.
    #[doc(alias = "GetEntryList")]
    pub fn entry_list(
        &self,
        output: &mut [CompressedEntry],
        offset: i64,
        size: i64,
    ) -> Result<usize> {
        let error = fs::UNEXPECTED_IN_COMPRESSED_STORAGE_A;
        self.core.table.entry_list(output, offset, size, error)
    }

    fn entry_range(&self, offset: i64) -> Result<EntryRange> {
        let access = self.core.accesses(offset, 1)?.next()?;
        let Access {
            entry, entry_size, ..
        } = access.ok_or(fs::UNEXPECTED_IN_COMPRESSED_STORAGE_A)?;
        Ok(EntryRange {
            offset: entry.virtual_offset,
            size: entry_size,
            physical_size: entry.physical_size,
            is_block_alignment_required: entry.compression_type.is_block_alignment_required(),
        })
    }

    #[doc(alias = "FindBuffer")]
    fn take_block(&self, offset: i64) -> Option<Block<'_>> {
        let mut cache = self.cache.lock();
        let (index, _) = cache.ranges().find(|(_, range)| range.contains(offset))?;
        match cache.take(&*self.manager, index) {
            Taken::Block(block) => Some(block),
            Taken::Lost(_) => None,
        }
    }

    #[doc(alias = "StoreAssociateBuffer")]
    fn store_block(&self, block: Block<'_>) {
        let mut cache = self.cache.lock();
        let index = cache.free_index().unwrap_or_else(|oldest| {
            cache.remove(&*self.manager, oldest);
            oldest
        });
        cache.store(index, block, Self::CACHE_ATTRIBUTE);
    }

    /// Reads from the cache as long as it has the whole next entry.
    fn read_head_cache(
        &self,
        offset: &mut i64,
        buffer: &mut &mut [u8],
        head: &mut EntryRange,
        tail: &EntryRange,
    ) -> Result {
        while head.size > 0 && head.offset < tail.end() {
            let mut position = 0;
            let part = align_down(*offset - head.offset, self.cache_block_size as i64);
            let mut part_offset = head.offset + part;
            while part_offset < head.end() && position < buffer.len() {
                let Some(block) = self.take_block(part_offset) else {
                    return Ok(());
                };
                let size = block.copy_to(*offset + position as i64, &mut buffer[position..]);
                position += size;
                part_offset = block.range.end();
                self.store_block(block);
                if size == 0 {
                    return Ok(());
                }
            }
            *buffer = &mut mem::take(buffer)[position..];
            *offset += position as i64;

            let end = head.end();
            *head = if end == tail.offset {
                *tail
            } else if end < tail.end() {
                self.entry_range(end)?
            } else {
                EntryRange::empty(end)
            };
        }
        Ok(())
    }

    /// Reads from the cache as long as it has the whole last entry.
    fn read_tail_cache(
        &self,
        offset: i64,
        buffer: &mut &mut [u8],
        head: &EntryRange,
        tail: &mut EntryRange,
    ) -> Result {
        while tail.offset >= offset {
            let start = (tail.offset - offset) as usize;
            let Some(output) = buffer.get_mut(start..) else {
                return Ok(());
            };
            let mut position = 0;
            while position < output.len() {
                let part_offset = tail.offset + position as i64;
                let Some(block) = self.take_block(part_offset) else {
                    return Ok(());
                };
                position += block.copy_to(part_offset, &mut output[position..]);
                self.store_block(block);
            }
            *buffer = &mut mem::take(buffer)[..start];

            let next = match tail.offset > 0 {
                true => Some(self.entry_range(tail.offset - 1)?),
                false => None,
            };
            match next.filter(|next| next.offset != head.offset) {
                Some(next) => *tail = next,
                None => {
                    *tail = EntryRange::empty(tail.offset);
                    break;
                }
            }
        }
        Ok(())
    }

    /// Gives the content of a whole entry to the cache, in parts.
    fn store_entry(&self, range: &EntryRange, data: &[u8]) -> Result {
        let mut offset = range.offset;
        for part in data.chunks(self.cache_block_size) {
            let block = match self.take_block(offset) {
                Some(block) => block,
                None => {
                    let buffer =
                        allocate_buffer(&*self.manager, part.len(), Self::CACHE_ATTRIBUTE)?;
                    let range = BlockRange {
                        offset,
                        size: part.len(),
                    };
                    let mut block = Block::new(range, buffer);
                    block.data_mut().copy_from_slice(part);
                    block.is_cached = true;
                    block
                }
            };
            offset += part.len() as i64;
            self.store_block(block);
        }
        Ok(())
    }
}

impl<T, D> Drop for CompressedStorage<T, D> {
    #[doc(alias = "Finalize")]
    fn drop(&mut self) {
        self.cache.lock().clear(&*self.manager);
    }
}

impl<T, D> fmt::Debug for CompressedStorage<T, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompressedStorage")
            .field("table", &self.core.table)
            .field("storage_size", &self.storage_size)
            .finish_non_exhaustive()
    }
}

impl<T: Storage, D: Storage> AsynchronousAccessSplitter for CompressedStorage<T, D> {
    fn query_appropriate_offset(
        &self,
        offset: i64,
        access_size: i64,
        alignment: i64,
    ) -> Result<i64> {
        self.core
            .query_appropriate_offset(offset, access_size, alignment)
    }
}

impl<T: Storage, D: Storage> Storage for CompressedStorage<T, D> {
    /// Reads up to the end of the storage. What is behind it in the buffer stays as it was.
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        if !(0..=self.storage_size).contains(&offset) {
            return Err(fs::INVALID_OFFSET);
        }
        let size = (self.storage_size - offset).min(buffer.len() as i64) as usize;
        let mut offset = offset;
        let mut buffer = &mut buffer[..size];

        let mut head = self.entry_range(offset)?;
        let mut tail = match offset + size as i64 <= head.end() {
            true => head,
            false => self.entry_range(offset + size as i64 - 1)?,
        };
        if self.cache.lock().max_count() > 0 {
            self.read_head_cache(&mut offset, &mut buffer, &mut head, &tail)?;
            if buffer.is_empty() {
                return Ok(());
            }
            self.read_tail_cache(offset, &mut buffer, &head, &mut tail)?;
            if buffer.is_empty() {
                return Ok(());
            }
        }

        let end = offset + buffer.len() as i64;
        let is_head_partial =
            head.is_block_alignment_required && (offset != head.offset || end < head.end());
        let is_tail_partial = tail.is_block_alignment_required
            && end != tail.end()
            && (!is_head_partial || head.end() < end);
        let read_start = match head.is_block_alignment_required {
            true => head.offset,
            false => offset,
        };
        let read_end = match tail.is_block_alignment_required {
            true => tail.end(),
            false => end,
        };
        let error = fs::UNEXPECTED_IN_COMPRESSED_STORAGE_A;
        self.core
            .read(read_start, read_end - read_start, &mut |size, fill| {
                let partial = if is_head_partial && head.contains(offset) {
                    &head
                } else if is_tail_partial && tail.contains(offset) {
                    &tail
                } else {
                    // Damaged tables can give other sizes for the same offset.
                    let output = buffer.split_off_mut(..size).ok_or(error)?;
                    offset += size as i64;
                    return fill(output);
                };

                if size as i64 != partial.size || size > PooledBuffer::MAX_SIZE {
                    return Err(fs::UNEXPECTED_IN_COMPRESSED_STORAGE_D);
                }
                let mut block = PooledBuffer::new(size, size);
                let block = &mut block[..size];
                fill(block)?;
                let data = &block[(offset - partial.offset) as usize..];
                let output = buffer
                    .split_off_mut(..data.len().min(buffer.len()))
                    .ok_or(error)?;
                output.copy_from_slice(&data[..output.len()]);
                offset += output.len() as i64;

                let is_worth_it = partial.physical_size as usize > self.cache_physical_size_min;
                match is_worth_it && self.cache.lock().max_count() > 0 {
                    true => self.store_entry(partial, block),
                    false => Ok(()),
                }
            })
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_COMPRESSED_STORAGE)
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    /// Upstream returns the error of another storage here.
    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_INDIRECT_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        Ok(self.core.table.offsets()?.end)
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
            OperationId::INVALIDATE => {
                self.cache.lock().clear(&*self.manager);
                self.core.table.invalidate_cache()?;
                self.core.data.invalidate(0, i64::MAX)
            }
            OperationId::QUERY_RANGE => {
                if output.len() != size_of::<QueryRangeInfo>() {
                    return Err(fs::INVALID_ARGUMENT.into());
                }
                if size <= 0 {
                    return Ok(());
                }
                // Upstream does not return what it finds out either.
                self.core
                    .for_each_physical_range(offset, size, |offset, size| {
                        self.core.data.query_range(offset, size).map(drop)
                    })
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_COMPRESSED_STORAGE),
        }
    }
}
