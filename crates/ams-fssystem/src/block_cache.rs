// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Blocks of a storage in buffers of a [`BufferManager`].

use alloc::vec::Vec;
use core::mem;

use ams_fs::{BufferAttribute, BufferManager, CacheHandle};
use ams_results::{Result, fs};

use crate::buffers::ManagedBuffer;

/// Where a block is in the storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockRange {
    pub offset: i64,
    pub size: usize,
}

impl BlockRange {
    #[doc(alias = "GetEndOffset")]
    pub const fn end(&self) -> i64 {
        self.offset + self.size as i64
    }

    #[doc(alias = "IsIncluded")]
    pub const fn contains(&self, offset: i64) -> bool {
        self.offset <= offset && offset < self.end()
    }

    pub const fn contains_range(&self, other: &Self) -> bool {
        self.offset <= other.offset && other.end() <= self.end()
    }

    const fn overlaps(&self, other: &Self) -> bool {
        self.offset < other.end() && other.offset < self.end()
    }
}

/// A block that is out of the cache. Its memory goes back when it is dropped.
#[doc(alias = "CacheEntry")]
#[derive(Debug)]
pub struct Block<'a> {
    pub range: BlockRange,
    /// Whether the buffer has the content of the block.
    pub is_cached: bool,
    /// Whether the content is newer than the one of the storage.
    pub is_write_back: bool,
    buffer: ManagedBuffer<'a>,
}

impl<'a> Block<'a> {
    /// Makes a block without content in a buffer that is large enough.
    pub fn new(range: BlockRange, buffer: ManagedBuffer<'a>) -> Self {
        assert!(range.size <= buffer.len());
        Self {
            range,
            is_cached: false,
            is_write_back: false,
            buffer,
        }
    }

    pub fn data(&self) -> &[u8] {
        &self.buffer[..self.range.size]
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.buffer[..self.range.size]
    }

    /// Copies what is at `offset` of the storage, and returns how much of the output that is.
    pub fn copy_to(&self, offset: i64, output: &mut [u8]) -> usize {
        if !self.range.contains(offset) {
            return 0;
        }
        let data = &self.data()[(offset - self.range.offset) as usize..];
        let size = data.len().min(output.len());
        output[..size].copy_from_slice(&data[..size]);
        size
    }
}

/// A block in the cache.
#[derive(Debug)]
struct Slot {
    range: BlockRange,
    lru_counter: u16,
    content: Content,
}

#[derive(Debug)]
enum Content {
    /// The buffer manager can take the memory for something else.
    Cache(CacheHandle),
    /// The content has to be written back before that.
    WriteBack(&'static mut [u8]),
}

/// What [`BlockCache::take`] has found.
#[derive(Debug)]
pub enum Taken<'a> {
    Block(Block<'a>),
    /// The buffer manager has used the memory for something else.
    Lost(BlockRange),
}

/// A fixed number of blocks.
///
/// This knows neither the buffer manager nor the storage. Write back the blocks before this is
/// dropped, and call [`clear`](Self::clear).
#[doc(alias = "BlockCacheManager")]
#[derive(Debug)]
pub struct BlockCache(Vec<Option<Slot>>);

impl BlockCache {
    #[doc(alias = "Initialize")]
    pub fn new(max_count: usize) -> Result<Self> {
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(max_count)
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_MAKE_UNIQUE)?;
        slots.resize_with(max_count, || None);
        Ok(Self(slots))
    }

    /// Returns the ranges and the places of all blocks.
    pub fn ranges(&self) -> impl Iterator<Item = (usize, BlockRange)> {
        let slots = self.0.iter().enumerate();
        slots.filter_map(|(index, slot)| Some((index, slot.as_ref()?.range)))
    }

    /// Returns the range of the block at `index`, if there is one.
    pub fn range(&self, index: usize) -> Option<BlockRange> {
        self.0[index].as_ref().map(|slot| slot.range)
    }

    /// Takes out a block.
    ///
    /// # Panics
    ///
    /// Panics if there is no block at `index`.
    #[doc(alias = "AcquireCacheEntry")]
    pub fn take<'a>(&mut self, manager: &'a dyn BufferManager, index: usize) -> Taken<'a> {
        let slot = self.0[index].take().expect("there is no such block");
        let (buffer, is_write_back) = match slot.content {
            Content::Cache(handle) => (manager.acquire_cache(handle), false),
            Content::WriteBack(buffer) => (Some(buffer), true),
        };
        match buffer {
            Some(buffer) => Taken::Block(Block {
                range: slot.range,
                is_cached: true,
                is_write_back,
                buffer: ManagedBuffer::new(manager, buffer),
            }),
            None => Taken::Lost(slot.range),
        }
    }

    /// Returns a place without a block, or as an error the place of the block that was not used for
    /// the longest time. All blocks get older by that.
    ///
    /// # Panics
    ///
    /// Panics if the cache has no places at all.
    #[doc(alias = "GetEmptyCacheEntryIndex")]
    pub fn free_index(&mut self) -> Result<usize, usize> {
        let mut empty = None;
        let mut oldest: Option<(usize, u16)> = None;
        for (index, slot) in self.0.iter_mut().enumerate() {
            let Some(slot) = slot else {
                empty = empty.or(Some(index));
                continue;
            };
            slot.lru_counter = slot.lru_counter.saturating_add(1);
            if oldest.is_none_or(|(_, counter)| counter < slot.lru_counter) {
                oldest = Some((index, slot.lru_counter));
            }
        }
        match (empty, oldest) {
            (Some(index), _) => Ok(index),
            (None, Some((index, _))) => Err(index),
            (None, None) => panic!("the cache has no places"),
        }
    }

    /// Puts a block to an empty place, and returns whether it is there. If another block has a part
    /// of the same range, this one is dropped.
    #[doc(alias = "SetCacheEntry")]
    #[doc(alias = "ExistsRedundantCacheEntry")]
    pub fn store(&mut self, index: usize, block: Block<'_>, attribute: BufferAttribute) -> bool {
        debug_assert!(block.is_cached && self.0[index].is_none());
        let range = block.range;
        if self.ranges().any(|(_, other)| other.overlaps(&range)) {
            return false;
        }
        self.0[index] = Some(Slot {
            range,
            lru_counter: 0,
            content: match block.is_write_back {
                true => Content::WriteBack(block.buffer.into_inner()),
                false => Content::Cache(block.buffer.register_cache(attribute)),
            },
        });
        true
    }

    /// Returns the block that waits the longest to be written back.
    pub fn oldest_write_back(&self) -> Option<usize> {
        let mut oldest: Option<(usize, u16)> = None;
        for (index, slot) in self.0.iter().enumerate() {
            if let Some(slot) = slot
                && matches!(slot.content, Content::WriteBack(_))
                && oldest.is_none_or(|(_, counter)| counter < slot.lru_counter)
            {
                oldest = Some((index, slot.lru_counter));
            }
        }
        oldest.map(|(index, _)| index)
    }

    /// Writes a block with `write`, which gets its offset and its content, if the storage does not
    /// have the content yet. Whether that works or not, the block then stays in the cache with
    /// `attribute`, or is dropped if there is none.
    pub fn write_back(
        &mut self,
        manager: &dyn BufferManager,
        index: usize,
        attribute: Option<BufferAttribute>,
        write: impl FnOnce(i64, &[u8]) -> Result,
    ) -> Result {
        let mut result = Ok(());
        if let Some(slot) = &mut self.0[index]
            && let Content::WriteBack(buffer) = &mut slot.content
        {
            result = write(slot.range.offset, &buffer[..slot.range.size]);
            if let Some(attribute) = attribute {
                slot.content = Content::Cache(manager.register_cache(mem::take(buffer), attribute));
            }
        }
        if attribute.is_none() {
            self.remove(manager, index);
        }
        result
    }

    /// Drops a block, also one that was not written back.
    #[doc(alias = "InvalidateCacheEntry")]
    pub fn remove(&mut self, manager: &dyn BufferManager, index: usize) {
        if self.0[index].is_some() {
            drop(self.take(manager, index));
        }
    }

    /// Drops all blocks, also those that were not written back.
    #[doc(alias = "Invalidate")]
    pub fn clear(&mut self, manager: &dyn BufferManager) {
        for index in 0..self.0.len() {
            self.remove(manager, index);
        }
    }

    #[doc(alias = "GetCount")]
    pub fn max_count(&self) -> usize {
        self.0.len()
    }
}
