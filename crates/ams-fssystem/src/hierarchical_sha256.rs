// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A storage whose blocks have a SHA-256 or SHA3-256 hash each.

use alloc::vec::Vec;
use core::fmt;

use ams_crypto::constant_time_eq;
use ams_fs::{OperationId, Storage};
use ams_os::Mutex;
use ams_results::{Result, fs};

use crate::hash::{HASH_SIZE, Hash, HashAlgorithm};
use crate::thread_priority::ScopedThreadPriorityChanger;
use crate::util::{align_up, check_alignment};

/// A storage that checks every block that it reads. The hashes of the blocks are in memory, and a
/// master hash protects them.
///
/// Offsets and sizes must be multiples of the size of a block.
pub struct HierarchicalSha256Storage<S> {
    base: S,
    base_size: i64,
    block_size: usize,
    algorithm: HashAlgorithm,
    hashes: Mutex<Vec<u8>>,
}

impl<S: Storage> HierarchicalSha256Storage<S> {
    /// The number of layers with the master hash.
    pub const LAYER_COUNT: u32 = 3;

    /// Reads the hashes into `hashes`, which has the size of `hash_storage`, and checks them.
    ///
    /// # Errors
    ///
    /// - [`INVALID_HIERARCHICAL_SHA256_BLOCK_SIZE`](fs::INVALID_HIERARCHICAL_SHA256_BLOCK_SIZE) if the
    ///   size of a block is not a power of two or smaller than a hash. Upstream only asserts this.
    /// - [`HIERARCHICAL_SHA256_BASE_STORAGE_TOO_LARGE`](fs::HIERARCHICAL_SHA256_BASE_STORAGE_TOO_LARGE)
    ///   if two layers of hashes cannot protect the data.
    /// - [`HIERARCHICAL_SHA256_HASH_VERIFICATION_FAILED`](fs::HIERARCHICAL_SHA256_HASH_VERIFICATION_FAILED)
    ///   if the master hash does not match.
    #[doc(alias = "Initialize")]
    pub fn new(
        master_hash: &Hash,
        hash_storage: impl Storage,
        base: S,
        block_size: usize,
        mut hashes: Vec<u8>,
        algorithm: HashAlgorithm,
    ) -> Result<Self> {
        if !block_size.is_power_of_two() || block_size < HASH_SIZE {
            return Err(fs::INVALID_HIERARCHICAL_SHA256_BLOCK_SIZE);
        }
        let base_size = base.size()?;
        let hashes_per_block = (block_size / HASH_SIZE) as u128;
        if base_size as i128 as u128 > HASH_SIZE as u128 * hashes_per_block * hashes_per_block {
            return Err(fs::HIERARCHICAL_SHA256_BASE_STORAGE_TOO_LARGE);
        }
        hash_storage.read(0, &mut hashes)?;
        if !constant_time_eq(master_hash, &algorithm.hash(&hashes)) {
            return Err(fs::HIERARCHICAL_SHA256_HASH_VERIFICATION_FAILED);
        }
        Ok(Self {
            base,
            base_size,
            block_size,
            algorithm,
            hashes: Mutex::new(hashes),
        })
    }

    /// Checks the arguments, and returns the size of the range without what is behind the end.
    fn reduced_size(&self, offset: i64, size: i64) -> Result<i64> {
        let block_size = self.block_size as i64;
        check_alignment(offset, size, block_size)?;
        let end = align_up(offset.wrapping_add(size), block_size).min(self.base_size);
        Ok(end.wrapping_sub(offset))
    }

    fn reduced_len(&self, offset: i64, len: usize) -> Result<usize> {
        let size = self.reduced_size(offset, len as i64)?;
        usize::try_from(size).map_err(|_| fs::INVALID_SIZE)
    }

    /// Returns where the hash of a block is. In a damaged archive that can be behind the last one.
    fn hash_range(&self, offset: i64) -> core::ops::Range<usize> {
        let start = offset as usize / self.block_size * HASH_SIZE;
        start..start + HASH_SIZE
    }
}

impl<S> fmt::Debug for HierarchicalSha256Storage<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HierarchicalSha256Storage")
            .field("base_size", &self.base_size)
            .field("block_size", &self.block_size)
            .field("algorithm", &self.algorithm)
            .finish_non_exhaustive()
    }
}

impl<S: Storage> Storage for HierarchicalSha256Storage<S> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let size = self.reduced_len(offset, buffer.len())?;
        self.base.read(offset, &mut buffer[..size])?;
        // Upstream leaves here what was in the buffer before.
        buffer[size..].fill(0);

        let _priority = ScopedThreadPriorityChanger::relative(1);
        for (index, block) in buffer[..size].chunks(self.block_size).enumerate() {
            let hash = self.algorithm.hash(block);
            let range = self.hash_range(offset + (index * self.block_size) as i64);
            let hashes = self.hashes.lock();
            let is_valid = hashes
                .get(range)
                .is_some_and(|expected| constant_time_eq(expected, &hash));
            drop(hashes);
            if !is_valid {
                buffer.fill(0);
                return Err(fs::HIERARCHICAL_SHA256_HASH_VERIFICATION_FAILED);
            }
        }
        Ok(())
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let size = self.reduced_len(offset, buffer.len())?;
        for (index, block) in buffer[..size].chunks(self.block_size).enumerate() {
            let hash = {
                let _priority = ScopedThreadPriorityChanger::relative(1);
                self.algorithm.hash(block)
            };
            let offset = offset + (index * self.block_size) as i64;
            self.base.write(offset, block)?;
            if let Some(entry) = self.hashes.lock().get_mut(self.hash_range(offset)) {
                entry.copy_from_slice(&hash);
            }
        }
        Ok(())
    }

    fn flush(&self) -> Result {
        self.base.flush()
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_HIERARCHICAL_SHA256_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        self.base.size()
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
            return self.base.invalidate(offset, size);
        }
        if size == 0 {
            return Ok(());
        }
        let size = self.reduced_size(offset, size)?;
        self.base
            .operate_range(output, operation, offset, size, input)
    }
}
