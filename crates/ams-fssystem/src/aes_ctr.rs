// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Storages with AES in CTR mode.

use alloc::sync::Arc;
use core::fmt;

use ams_crypto::{Block, Ctr};
use ams_fs::{AesCtrKeyTypes, OperationId, QueryRangeInfo, Storage};
use ams_os::Mutex;
use ams_results::{Result, fs};

use crate::cipher::{AES_BLOCK_SIZE, Aes128, AesKey};
use crate::thread_priority::ScopedThreadPriorityChanger;
use crate::util::{check_alignment, check_query_output, merge_query_output};
use crate::{NcaCrypto, PooledBuffer, add_counter};

/// Returns the counter for `offset` in a stream whose counters begin with `upper`.
#[doc(alias = "AesCtrStorage::MakeIv")]
pub fn aes_ctr_iv(upper: u64, offset: i64) -> Block {
    let lower = offset as u64 / AES_BLOCK_SIZE as u64;
    (u128::from(upper) << 64 | u128::from(lower)).to_be_bytes()
}

/// Returns the counter `size` bytes behind `iv`. The size is a multiple of a block.
pub(crate) fn advance_iv(iv: &Block, size: i64) -> Block {
    let mut iv = *iv;
    add_counter(&mut iv, (size / AES_BLOCK_SIZE as i64) as u64);
    iv
}

/// A storage that decrypts and encrypts in software.
///
/// Offsets and sizes must be multiples of 16.
pub struct AesCtrStorage<S> {
    base: S,
    cipher: Aes128,
    iv: Block,
}

impl<S: Storage> AesCtrStorage<S> {
    pub fn new(base: S, key: &AesKey, iv: Block) -> Self {
        Self {
            base,
            cipher: Aes128::new(key),
            iv,
        }
    }

    fn cipher_at(&self, offset: i64) -> Ctr<&Aes128> {
        Ctr::new(&self.cipher, &advance_iv(&self.iv, offset))
    }
}

impl<S> fmt::Debug for AesCtrStorage<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AesCtrStorage").finish_non_exhaustive()
    }
}

impl<S: Storage> Storage for AesCtrStorage<S> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_alignment(offset, buffer.len() as i64, AES_BLOCK_SIZE as i64)?;
        self.base.read(offset, buffer)?;

        let _priority = ScopedThreadPriorityChanger::relative(1);
        self.cipher_at(offset).apply(buffer);
        Ok(())
    }

    /// Upstream encrypts in place if devices can use the buffer. That would change the data of the
    /// caller, so here the pool always has the encrypted data.
    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_alignment(offset, buffer.len() as i64, AES_BLOCK_SIZE as i64)?;
        let mut work_buffer = PooledBuffer::new(buffer.len(), AES_BLOCK_SIZE);
        let mut cipher = self.cipher_at(offset);
        let mut offset = offset;
        for chunk in buffer.chunks(work_buffer.len()) {
            let encrypted = &mut work_buffer[..chunk.len()];
            {
                let _priority = ScopedThreadPriorityChanger::relative(1);
                cipher.update(encrypted, chunk);
            }
            self.base.write(offset, encrypted)?;
            offset = offset.wrapping_add(chunk.len() as i64);
        }
        Ok(())
    }

    fn flush(&self) -> Result {
        self.base.flush()
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_AES_CTR_STORAGE)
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
        if operation != OperationId::INVALIDATE {
            if size == 0 {
                if operation == OperationId::QUERY_RANGE {
                    check_query_output(output)?;
                    output.fill(0);
                }
                return Ok(());
            }
            check_alignment(offset, size, AES_BLOCK_SIZE as i64)?;
        }
        if operation == OperationId::QUERY_RANGE {
            check_query_output(output)?;
        }
        self.base
            .operate_range(output, operation, offset, size, input)?;
        if operation == OperationId::QUERY_RANGE {
            let info = key_type_info(AesCtrKeyTypes::INTERNAL_KEY_FOR_SOFTWARE_AES);
            merge_query_output(output, &info)?;
        }
        Ok(())
    }
}

pub(crate) fn key_type_info(aes_ctr_key_types: AesCtrKeyTypes) -> QueryRangeInfo {
    let mut info = QueryRangeInfo::default();
    info.aes_ctr_key_types = aes_ctr_key_types;
    info
}

/// A key that only [`NcaCrypto`] can use.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AesCtrKey {
    /// A key from the header of an archive. The other fields tell which key has encrypted it.
    Internal {
        encrypted_key: AesKey,
        key_index: u8,
        key_generation: u8,
    },
    /// The access key that belongs to a ticket.
    External(AesKey),
}

impl AesCtrKey {
    pub(crate) fn key_type(&self) -> AesCtrKeyTypes {
        match self {
            Self::Internal { .. } => AesCtrKeyTypes::INTERNAL_KEY_FOR_HARDWARE_AES,
            Self::External(_) => AesCtrKeyTypes::EXTERNAL_KEY_FOR_HARDWARE_AES,
        }
    }

    /// Decrypts with the help of a buffer from the pool.
    #[doc(alias = "ComputeCtr")]
    pub(crate) fn decrypt(&self, crypto: &dyn NcaCrypto, data: &mut [u8], iv: &Block) {
        /// Keeps large requests from taking all buffers together.
        #[doc(alias = "s_large_work_buffer_mutex")]
        static LARGE_REQUEST: Mutex<()> = Mutex::new(());
        const LARGE_REQUEST_SIZE_MIN: usize = 256 << 10;
        const WORK_BUFFER_SIZE_MIN: usize = 16 << 10;

        let is_large = data.len() >= LARGE_REQUEST_SIZE_MIN;
        let _large_request = is_large.then(|| LARGE_REQUEST.lock());
        let mut work_buffer = PooledBuffer::new_large(data.len(), WORK_BUFFER_SIZE_MIN);
        let mut iv = *iv;
        for chunk in data.chunks_mut(work_buffer.len()) {
            let decrypted = &mut work_buffer[..chunk.len()];
            crypto.decrypt_aes_ctr(decrypted, chunk, self, &iv);
            chunk.copy_from_slice(decrypted);
            iv = advance_iv(&iv, chunk.len() as i64);
        }
    }
}

impl fmt::Debug for AesCtrKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Internal { .. } => "Internal",
            Self::External(_) => "External",
        })
    }
}

/// A storage that lets [`NcaCrypto`] decrypt, which has a key that never leaves the hardware.
///
/// It can only be read, at offsets and with sizes that are multiples of 16.
pub struct AesCtrStorageExternal<S> {
    base: S,
    crypto: Arc<dyn NcaCrypto>,
    key: AesCtrKey,
    iv: Block,
}

impl<S: Storage> AesCtrStorageExternal<S> {
    pub fn new(base: S, crypto: Arc<dyn NcaCrypto>, key: AesCtrKey, iv: Block) -> Self {
        Self {
            base,
            crypto,
            key,
            iv,
        }
    }
}

impl<S> fmt::Debug for AesCtrStorageExternal<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AesCtrStorageExternal")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl<S: Storage> Storage for AesCtrStorageExternal<S> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_alignment(offset, buffer.len() as i64, AES_BLOCK_SIZE as i64)?;
        self.base.read(offset, buffer)?;

        let _priority = ScopedThreadPriorityChanger::relative(1);
        let iv = advance_iv(&self.iv, offset);
        self.key.decrypt(&*self.crypto, buffer, &iv);
        Ok(())
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_AES_CTR_STORAGE_EXTERNAL)
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_AES_CTR_STORAGE_EXTERNAL)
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
        if operation == OperationId::QUERY_RANGE {
            check_query_output(output)?;
            self.base
                .operate_range(output, operation, offset, size, input)?;
            return merge_query_output(output, &key_type_info(self.key.key_type()));
        }
        self.base
            .operate_range(output, operation, offset, size, input)
    }
}
