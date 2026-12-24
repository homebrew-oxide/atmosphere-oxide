// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A small cache for a storage that is slow to read, because it checks what it reads.

use alloc::vec::Vec;
use core::fmt;

use ams_fs::{OperationId, Storage};
use ams_os::Mutex;
use ams_results::{Result, fs};

use crate::util::is_aligned;

/// Blocks in the order of their last use, with the last one first.
#[doc(alias = "LruListCache")]
struct Blocks {
    /// The offset of each block and its index in `bytes`.
    order: Vec<(Option<i64>, usize)>,
    bytes: Vec<u8>,
}

/// A storage that keeps the last blocks that were read. Accesses with any other size than one block
/// go to the storage below.
pub struct ReadOnlyBlockCacheStorage<S> {
    base: S,
    block_size: usize,
    blocks: Mutex<Blocks>,
}

impl<S: Storage> ReadOnlyBlockCacheStorage<S> {
    /// Uses `bytes` for the blocks.
    ///
    /// # Errors
    ///
    /// [`ALLOCATION_MEMORY_FAILED_NEW`](fs::ALLOCATION_MEMORY_FAILED_NEW) if there is no memory for the
    /// list of blocks.
    ///
    /// # Panics
    ///
    /// Panics if `block_size` is not a power of two, or if `bytes` has less than one block.
    pub fn new(base: S, block_size: usize, bytes: Vec<u8>) -> Result<Self> {
        assert!(block_size.is_power_of_two() && bytes.len() >= block_size);
        let block_count = bytes.len() / block_size;
        let mut order = Vec::new();
        order
            .try_reserve_exact(block_count)
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
        order.extend((0..block_count).map(|index| (None, index)));
        Ok(Self {
            base,
            block_size,
            blocks: Mutex::new(Blocks { order, bytes }),
        })
    }
}

impl<S> fmt::Debug for ReadOnlyBlockCacheStorage<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadOnlyBlockCacheStorage")
            .field("block_size", &self.block_size)
            .finish_non_exhaustive()
    }
}

impl<S: Storage> Storage for ReadOnlyBlockCacheStorage<S> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        let size = self.block_size;
        if buffer.len() != size || !is_aligned(offset, size as i64) {
            return self.base.read(offset, buffer);
        }
        {
            let blocks = &mut *self.blocks.lock();
            let mut keys = blocks.order.iter();
            if let Some(position) = keys.position(|&(key, _)| key == Some(offset)) {
                blocks.order[..=position].rotate_right(1);
                let (_, index) = blocks.order[0];
                buffer.copy_from_slice(&blocks.bytes[index * size..][..size]);
                return Ok(());
            }
        }
        self.base.read(offset, buffer)?;

        let blocks = &mut *self.blocks.lock();
        blocks.order.rotate_right(1);
        let (key, index) = &mut blocks.order[0];
        *key = Some(offset);
        blocks.bytes[*index * size..][..size].copy_from_slice(buffer);
        Ok(())
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_BLOCK_CACHE_STORAGE)
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_READ_ONLY_BLOCK_CACHE_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        self.base.size()
    }

    /// Invalidation forgets all blocks, and does not reach the storage below.
    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        if operation == OperationId::INVALIDATE {
            let mut blocks = self.blocks.lock();
            blocks.order.iter_mut().for_each(|(key, _)| *key = None);
            return Ok(());
        }
        self.base
            .operate_range(output, operation, offset, size, input)
    }
}
