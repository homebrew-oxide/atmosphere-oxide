// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A storage whose blocks have hashes in another storage.

use core::fmt;

use ams_crypto::constant_time_eq;
use ams_fs::{HashSalt, OperationId, Storage, check_access_range, try_buffer};
use ams_results::{Result, fs};

use crate::PooledBuffer;
use crate::hash::{HASH_SIZE, Hash, HashAlgorithm};
use crate::thread_priority::ScopedThreadPriorityChanger;
use crate::util::{align_up, check_alignment};

/// The bit of the last byte that hashes in writable storages have. Without it the block is empty.
const VALIDATION_BIT: u8 = 0x80;

/// What an [`IntegrityVerificationStorage`] needs to know.
#[derive(Clone, Copy, Debug)]
pub struct IntegritySettings {
    /// The size of a block with a hash, a power of two.
    pub block_size: i64,
    /// The size of a block in the storage of the hashes.
    #[doc(alias = "upper_layer_verification_block_size")]
    pub hash_block_size: i64,
    pub algorithm: HashAlgorithm,
    pub salt: Option<HashSalt>,
    /// Whether this has data and no hashes of another layer. It only changes the error.
    pub is_real_data: bool,
    pub is_writable: bool,
    /// Whether damaged blocks read as zeros, without an error.
    #[doc(alias = "allow_cleared_blocks")]
    pub allows_cleared_blocks: bool,
}

/// A storage that checks the hash of every block, and updates it when the block is written.
///
/// Offsets and sizes must be multiples of a block, also at the end of the data. There the buffer has
/// zeros behind the data.
pub struct IntegrityVerificationStorage<H, D> {
    hashes: H,
    data: D,
    settings: IntegritySettings,
}

impl<H: Storage, D: Storage> IntegrityVerificationStorage<H, D> {
    /// # Panics
    ///
    /// Panics if the size of a block is not a power of two or smaller than a hash.
    #[doc(alias = "Initialize")]
    pub const fn new(hashes: H, data: D, settings: IntegritySettings) -> Self {
        let block_size = settings.block_size;
        assert!(block_size >= HASH_SIZE as i64 && block_size.cast_unsigned().is_power_of_two());
        Self {
            hashes,
            data,
            settings,
        }
    }

    pub const fn block_size(&self) -> i64 {
        self.settings.block_size
    }

    /// Returns where the hashes of a range are, and their size.
    const fn hash_range(&self, offset: i64, size: i64) -> (i64, i64) {
        let block_size = self.settings.block_size;
        let hash_size = HASH_SIZE as i64;
        (
            offset / block_size * hash_size,
            size / block_size * hash_size,
        )
    }

    #[doc(alias = "CalcBlockHash")]
    fn hash(&self, block: &[u8]) -> Hash {
        let algorithm = self.settings.algorithm;
        if !self.settings.is_writable {
            return algorithm.hash(block);
        }
        let mut hash = match &self.settings.salt {
            Some(salt) => algorithm.hash_parts(&[&salt.0, block]),
            None => algorithm.hash(block),
        };
        hash[HASH_SIZE - 1] |= VALIDATION_BIT;
        hash
    }

    #[doc(alias = "VerifyHash")]
    fn check_block(&self, block: &[u8], hash: &[u8]) -> Result {
        if self.settings.is_writable && is_cleared(hash)? {
            return Err(fs::CLEARED_REAL_DATA_VERIFICATION_FAILED);
        }
        if constant_time_eq(hash, &self.hash(block)) {
            return Ok(());
        }
        Err(match self.settings.is_real_data {
            true => fs::UNCLEARED_REAL_DATA_VERIFICATION_FAILED,
            false => fs::NON_REAL_DATA_VERIFICATION_FAILED,
        })
    }

    #[doc(alias = "ReadBlockSignature")]
    fn read_hashes(&self, offset: i64, hashes: &mut [u8]) -> Result {
        let (offset, _) = self.hash_range(offset, 0);
        if offset + hashes.len() as i64 > self.hashes.size()? {
            return Err(fs::OUT_OF_RANGE);
        }
        self.hashes.read(offset, hashes)
    }

    /// Checks the blocks in the buffer, and clears the wrong ones. Returns what was wrong with the last
    /// of them.
    fn check_blocks(&self, offset: i64, buffer: &mut [u8]) -> Result<Result> {
        let block_size = self.settings.block_size as usize;
        let hashes_size = buffer.len() / block_size * HASH_SIZE;
        let mut hashes = PooledBuffer::new(hashes_size, HASH_SIZE);
        let hashes_per_read = hashes.len() / HASH_SIZE;
        let mut offset = offset;
        let mut corruption = Ok(());
        for blocks in buffer.chunks_mut(hashes_per_read * block_size) {
            let hashes = &mut hashes[..blocks.len() / block_size * HASH_SIZE];
            self.read_hashes(offset, hashes)?;
            offset += blocks.len() as i64;

            let _priority = ScopedThreadPriorityChanger::relative(1);
            let hashes = hashes.chunks(HASH_SIZE);
            for (block, hash) in blocks.chunks_mut(block_size).zip(hashes) {
                let Err(error) = self.check_block(block, hash) else {
                    continue;
                };
                if !fs::INTEGRITY_VERIFICATION_STORAGE_CORRUPTED.contains(error) {
                    return Err(error);
                }
                block.fill(0);
                if error.code() != fs::CLEARED_REAL_DATA_VERIFICATION_FAILED
                    && !self.settings.allows_cleared_blocks
                {
                    corruption = Err(error);
                }
            }
        }
        Ok(corruption)
    }

    /// Writes the hashes of the blocks, and returns the size of all blocks that have one now.
    fn write_hashes(&self, offset: i64, buffer: &[u8]) -> (usize, Result) {
        let block_size = self.settings.block_size as usize;
        let hashes_size = buffer.len().div_ceil(block_size) * HASH_SIZE;
        let mut hashes = PooledBuffer::new(hashes_size, HASH_SIZE);
        let hashes_per_write = hashes.len() / HASH_SIZE;
        let mut size = 0;
        for blocks in buffer.chunks(hashes_per_write * block_size) {
            let hashes = &mut hashes[..blocks.len() / block_size * HASH_SIZE];
            {
                let _priority = ScopedThreadPriorityChanger::relative(1);
                let hashes = hashes.chunks_mut(HASH_SIZE);
                for (block, hash) in blocks.chunks(block_size).zip(hashes) {
                    hash.copy_from_slice(&self.hash(block));
                }
            }
            let (hash_offset, _) = self.hash_range(offset + size as i64, 0);
            if let Err(error) = self.hashes.write(hash_offset, hashes) {
                return (size, Err(error));
            }
            size += blocks.len();
        }
        (size, Ok(()))
    }

    /// Checks an offset, and returns how much of the range is before the end of the data.
    fn data_size_at(&self, offset: i64, size: i64) -> Result<i64> {
        let data_size = self.data.size()?;
        match (0..=data_size).contains(&offset) {
            true => Ok(size.min(data_size - offset)),
            false => Err(fs::INVALID_OFFSET),
        }
    }

    /// Removes the hashes of a range. The blocks read as zeros then.
    fn fill_zero(&self, offset: i64, size: i64) -> Result {
        let size = self.data_size_at(offset, size)?;
        let (hash_offset, hashes_size) = self.hash_range(offset, size);
        let buffer_size = hashes_size.min(self.settings.hash_block_size * 4).max(0);
        let zeros = try_buffer(
            buffer_size as usize,
            fs::ALLOCATION_MEMORY_FAILED_IN_INTEGRITY_VERIFICATION_STORAGE_A,
        )?;
        let mut position = 0;
        while position < hashes_size {
            let size = (hashes_size - position).min(buffer_size);
            self.hashes
                .write(hash_offset + position, &zeros[..size as usize])?;
            position += size;
        }
        Ok(())
    }

    /// Changes the hashes of a range, so that nobody can read the blocks any more.
    fn destroy_signature(&self, offset: i64, size: i64) -> Result {
        let size = self.data_size_at(offset, size)?;
        let (hash_offset, hashes_size) = self.hash_range(offset, size);
        let mut hashes = try_buffer(
            hashes_size.max(0) as usize,
            fs::ALLOCATION_MEMORY_FAILED_IN_INTEGRITY_VERIFICATION_STORAGE_B,
        )?;
        self.hashes.read(hash_offset, &mut hashes)?;
        for hash in hashes.chunks_mut(HASH_SIZE) {
            hash.iter_mut().for_each(|byte| *byte ^= 0xFF);
            hash[HASH_SIZE - 1] ^= VALIDATION_BIT;
        }
        self.hashes.write(hash_offset, &hashes)
    }
}

/// Returns whether a hash says that the block was never written.
fn is_cleared(hash: &[u8]) -> Result<bool> {
    if hash[HASH_SIZE - 1] & VALIDATION_BIT != 0 {
        return Ok(false);
    }
    match hash.iter().all(|&byte| byte == 0) {
        true => Ok(true),
        false => Err(fs::INVALID_ZERO_HASH),
    }
}

impl<H, D> fmt::Debug for IntegrityVerificationStorage<H, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IntegrityVerificationStorage")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

impl<H: Storage, D: Storage> Storage for IntegrityVerificationStorage<H, D> {
    /// Wrong blocks are zero in the buffer. After any other error the whole buffer is.
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let block_size = self.settings.block_size;
        let size = buffer.len() as i64;
        check_alignment(offset, size, block_size)?;
        let data_size = self.data.size()?;
        if offset > data_size {
            return Err(fs::INVALID_OFFSET);
        }
        check_access_range(offset, size, align_up(data_size, block_size))?;

        let (data, padding) = buffer.split_at_mut(size.min(data_size - offset) as usize);
        padding.fill(0);
        let result = match self.data.read(offset, data) {
            Ok(()) => self.check_blocks(offset, buffer),
            Err(error) => Err(error),
        };
        if result.is_err() {
            buffer.fill(0);
        }
        result.flatten()
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let block_size = self.settings.block_size;
        let size = buffer.len() as i64;
        check_alignment(offset, size, block_size)?;
        let data_size = self.data.size()?;
        if offset >= data_size {
            return Err(fs::INVALID_OFFSET);
        }
        check_access_range(offset, size, align_up(data_size, block_size))?;

        let data = &buffer[..size.min(data_size - offset) as usize];
        let (hashed_size, result) = self.write_hashes(offset, buffer);
        self.data
            .write(offset, &data[..hashed_size.min(data.len())])?;
        result
    }

    fn flush(&self) -> Result {
        self.hashes.flush()?;
        self.data.flush()
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_INTEGRITY_VERIFICATION_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        self.data.size()
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        match operation {
            OperationId::FILL_ZERO if self.settings.is_writable => self.fill_zero(offset, size),
            OperationId::DESTROY_SIGNATURE if self.settings.is_writable => {
                self.destroy_signature(offset, size)
            }
            OperationId::INVALIDATE => {
                if self.settings.is_writable {
                    return Err(
                        fs::UNSUPPORTED_OPERATE_RANGE_FOR_WRITABLE_INTEGRITY_VERIFICATION_STORAGE,
                    );
                }
                self.hashes.invalidate(0, i64::MAX)?;
                self.data.invalidate(offset, size)
            }
            OperationId::QUERY_RANGE => {
                let size = self.data_size_at(offset, size)?;
                self.data
                    .operate_range(output, operation, offset, size, input)
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_INTEGRITY_VERIFICATION_STORAGE),
        }
    }
}
