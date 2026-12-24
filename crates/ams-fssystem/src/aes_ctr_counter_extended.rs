// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! AES in CTR mode for patches, whose counters depend on when a range was changed.

use alloc::sync::Arc;
use core::fmt;

use ams_crypto::{Block, Ctr};
use ams_fs::{AesCtrKeyTypes, OperationId, Storage};
use ams_ncm_types::open_enums;
use ams_results::{Result, fs};
use bytemuck::{Pod, Zeroable};

use crate::aes_ctr::{AesCtrKey, aes_ctr_iv, key_type_info};
use crate::bucket_tree::{BucketTree, Entry};
use crate::cipher::{AES_BLOCK_SIZE, Aes128, AesKey};
use crate::thread_priority::ScopedThreadPriorityChanger;
use crate::util::{check_query_output, is_aligned, merge_query_output};
use crate::{NcaAesCtrUpperIv, NcaCrypto};

open_enums! {
    /// Whether a range of an [`AesCtrCounterExtendedStorage`] is encrypted.
    #[doc(alias = "AesCtrCounterExtendedStorage::Entry::Encryption")]
    pub struct Encryption(u8) {
        ENCRYPTED = 0,
        NOT_ENCRYPTED = 1,
    }
}

/// Tells how to decrypt a range.
#[doc(alias = "AesCtrCounterExtendedStorage::Entry")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed(4))]
pub struct AesCtrCounterExtendedEntry {
    pub offset: i64,
    #[doc(alias = "encryption_value")]
    pub encryption: Encryption,
    pub reserved: [u8; 3],
    pub generation: i32,
}

const _: () = assert!(size_of::<AesCtrCounterExtendedEntry>() == 0x10);
const _: () = assert!(align_of::<AesCtrCounterExtendedEntry>() == 4);

impl Entry for AesCtrCounterExtendedEntry {
    #[doc(alias = "GetOffset")]
    fn virtual_offset(&self) -> i64 {
        self.offset
    }
}

/// Decrypts for an [`AesCtrCounterExtendedStorage`].
#[doc(alias = "AesCtrCounterExtendedStorage::IDecryptor")]
#[derive(Clone)]
pub struct AesCtrDecryptor(DecryptorKind);

#[derive(Clone)]
enum DecryptorKind {
    Software(Arc<Aes128>),
    External {
        crypto: Arc<dyn NcaCrypto>,
        key: AesCtrKey,
    },
}

impl AesCtrDecryptor {
    #[doc(alias = "CreateSoftwareDecryptor")]
    pub fn software(key: &AesKey) -> Result<Self> {
        let cipher = ams_fs::try_arc(
            Aes128::new(key),
            fs::ALLOCATION_MEMORY_FAILED_IN_AES_CTR_COUNTER_EXTENDED_STORAGE_A,
        )?;
        Ok(Self(DecryptorKind::Software(cipher)))
    }

    #[doc(alias = "CreateExternalDecryptor")]
    pub fn external(crypto: Arc<dyn NcaCrypto>, key: AesCtrKey) -> Self {
        Self(DecryptorKind::External { crypto, key })
    }

    fn decrypt(&self, data: &mut [u8], iv: &Block) {
        match &self.0 {
            DecryptorKind::Software(cipher) => Ctr::new(&**cipher, iv).apply(data),
            DecryptorKind::External { crypto, key } => key.decrypt(&**crypto, data, iv),
        }
    }

    /// Upstream names the hardware also for keys that software uses.
    #[doc(alias = "HasExternalDecryptionKey")]
    fn key_type(&self) -> AesCtrKeyTypes {
        match &self.0 {
            DecryptorKind::Software(_) => AesCtrKeyTypes::INTERNAL_KEY_FOR_HARDWARE_AES,
            DecryptorKind::External { key, .. } => key.key_type(),
        }
    }
}

impl fmt::Debug for AesCtrDecryptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            DecryptorKind::Software(_) => "Software",
            DecryptorKind::External { .. } => "External",
        })
    }
}

/// A storage that decrypts ranges with a generation for each. A table has the generations.
///
/// `T` is the storage of the table, `D` has the data.
pub struct AesCtrCounterExtendedStorage<T, D> {
    /// Without entries there is no table.
    table: Option<BucketTree<AesCtrCounterExtendedEntry, T>>,
    data: D,
    secure_value: u32,
    counter_offset: i64,
    decryptor: AesCtrDecryptor,
}

impl<T, D> AesCtrCounterExtendedStorage<T, D> {
    pub const NODE_SIZE: usize = 16 << 10;
}

impl<T: Storage, D: Storage> AesCtrCounterExtendedStorage<T, D> {
    /// `counter_offset` is where the data is in the archive, a multiple of 16.
    #[doc(alias = "Initialize")]
    pub const fn new(
        table: Option<BucketTree<AesCtrCounterExtendedEntry, T>>,
        data: D,
        secure_value: u32,
        counter_offset: i64,
        decryptor: AesCtrDecryptor,
    ) -> Self {
        Self {
            table,
            data,
            secure_value,
            counter_offset,
            decryptor,
        }
    }

    /// Returns the table for a range that is not empty.
    fn table(&self) -> Result<&BucketTree<AesCtrCounterExtendedEntry, T>> {
        self.table.as_ref().ok_or(fs::OUT_OF_RANGE)
    }

    /// Copies the entries of a range to `output`, and returns how many there are.
    ///
    /// If the output is empty, this only counts them.
    #[doc(alias = "GetEntryList")]
    pub fn entry_list(
        &self,
        output: &mut [AesCtrCounterExtendedEntry],
        offset: i64,
        size: i64,
    ) -> Result<usize> {
        if size == 0 {
            return Ok(0);
        }
        let error = fs::INVALID_AES_CTR_COUNTER_EXTENDED_ENTRY_OFFSET;
        self.table()?.entry_list(output, offset, size, error)
    }
}

impl<T, D> fmt::Debug for AesCtrCounterExtendedStorage<T, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AesCtrCounterExtendedStorage")
            .field("table", &self.table)
            .field("counter_offset", &self.counter_offset)
            .field("decryptor", &self.decryptor)
            .finish_non_exhaustive()
    }
}

fn check_block_alignment(offset: i64, size: i64) -> Result {
    if !is_aligned(offset, AES_BLOCK_SIZE as i64) {
        return Err(fs::INVALID_OFFSET);
    }
    if !is_aligned(size, AES_BLOCK_SIZE as i64) {
        return Err(fs::INVALID_SIZE);
    }
    Ok(())
}

impl<T: Storage, D: Storage> Storage for AesCtrCounterExtendedStorage<T, D> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let size = buffer.len() as i64;
        check_block_alignment(offset, size)?;
        let table = self.table()?;
        if !table.offsets()?.contains_range(offset, size) {
            return Err(fs::OUT_OF_RANGE);
        }
        self.data.read(offset, buffer)?;

        let _priority = ScopedThreadPriorityChanger::relative(1);
        let error = fs::INVALID_AES_CTR_COUNTER_EXTENDED_ENTRY_OFFSET;
        let (offsets, mut visitor) = table.find_range(offset, size, error)?;
        if !is_aligned(visitor.entry().offset, AES_BLOCK_SIZE as i64) {
            return Err(error);
        }
        let mut current_offset = offset;
        let mut rest = buffer;
        while !rest.is_empty() {
            let entry = *visitor.entry();
            if entry.offset > current_offset {
                return Err(error);
            }
            let next_offset = if visitor.can_move_next() {
                visitor.move_next()?;
                let next_offset = visitor.entry().offset;
                if !offsets.contains(next_offset) {
                    return Err(error);
                }
                next_offset
            } else {
                offsets.end
            };
            if !is_aligned(next_offset, AES_BLOCK_SIZE as i64) || current_offset >= next_offset {
                return Err(error);
            }

            let size = (rest.len() as i64).min(next_offset - current_offset);
            let part;
            (part, rest) = rest.split_at_mut(size as usize);
            if entry.encryption == Encryption::ENCRYPTED {
                let upper_iv = NcaAesCtrUpperIv {
                    generation: entry.generation.cast_unsigned(),
                    secure_value: self.secure_value,
                };
                let counter_offset = self.counter_offset.wrapping_add(current_offset);
                let iv = aes_ctr_iv(upper_iv.value(), counter_offset);
                self.decryptor.decrypt(part, &iv);
            }
            current_offset += size;
        }
        Ok(())
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_AES_CTR_COUNTER_EXTENDED_STORAGE)
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_AES_CTR_COUNTER_EXTENDED_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        match &self.table {
            Some(table) => Ok(table.offsets()?.end),
            None => Ok(0),
        }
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
            OperationId::INVALIDATE => {
                if let Some(table) = &self.table {
                    table.invalidate_cache()?;
                }
                self.data.invalidate(0, i64::MAX)
            }
            OperationId::QUERY_RANGE => {
                check_query_output(output)?;
                if size == 0 {
                    output.fill(0);
                    return Ok(());
                }
                check_block_alignment(offset, size)?;
                if !self.table()?.offsets()?.contains_range(offset, size) {
                    return Err(fs::OUT_OF_RANGE);
                }
                self.data
                    .operate_range(output, operation, offset, size, input)?;
                merge_query_output(output, &key_type_info(self.decryptor.key_type()))
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_AES_CTR_COUNTER_EXTENDED_STORAGE),
        }
    }
}
