// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;

use ams_results::{Error, Result, fs};
use ams_sf::ObjectId;
use bytemuck::Zeroable;

use crate::{OperationId, QueryRangeInfo};

/// Something with bytes at fixed offsets, such as a partition or a part of a file.
///
/// Storages stack on top of each other: one decrypts what the next one reads, and so on. A storage
/// owns the one below, or shares it in an [`Arc`]. All methods can be called from several threads
/// at the same time.
#[doc(alias = "IStorage")]
pub trait Storage: Send + Sync {
    /// Fills the whole buffer.
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result;

    fn write(&self, offset: i64, buffer: &[u8]) -> Result;

    fn flush(&self) -> Result;

    fn set_size(&self, size: i64) -> Result;

    #[doc(alias = "GetSize")]
    fn size(&self) -> Result<i64>;

    /// Does something with a range that depends on `operation`, like the input and the output.
    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result;

    /// Forgets what is cached of a range.
    fn invalidate(&self, offset: i64, size: i64) -> Result {
        self.operate_range(&mut [], OperationId::INVALIDATE, offset, size, &[])
    }

    fn query_range(&self, offset: i64, size: i64) -> Result<QueryRangeInfo> {
        let mut info = QueryRangeInfo::zeroed();
        let output = bytemuck::bytes_of_mut(&mut info);
        self.operate_range(output, OperationId::QUERY_RANGE, offset, size, &[])?;
        Ok(info)
    }

    /// Returns the object behind this storage when a service has it.
    ///
    /// Servers in the middle use it to give their clients the same object ID.
    #[doc(alias = "GetDomainObjectId")]
    fn object_id(&self) -> Option<ObjectId> {
        None
    }
}

macro_rules! forward_storage {
    ($($owner:ty),+) => {$(
        impl<T: Storage + ?Sized> Storage for $owner {
            fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
                (**self).read(offset, buffer)
            }

            fn write(&self, offset: i64, buffer: &[u8]) -> Result {
                (**self).write(offset, buffer)
            }

            fn flush(&self) -> Result {
                (**self).flush()
            }

            fn set_size(&self, size: i64) -> Result {
                (**self).set_size(size)
            }

            fn size(&self) -> Result<i64> {
                (**self).size()
            }

            fn operate_range(
                &self,
                output: &mut [u8],
                operation: OperationId,
                offset: i64,
                size: i64,
                input: &[u8],
            ) -> Result {
                (**self).operate_range(output, operation, offset, size, input)
            }

            fn object_id(&self) -> Option<ObjectId> {
                (**self).object_id()
            }
        }
    )+};
}

forward_storage!(&T, Box<T>, Arc<T>);

/// Checks that a range is valid and ends within `total_size`.
#[doc(alias = "CheckAccessRange")]
pub fn check_access_range(offset: i64, size: i64, total_size: i64) -> Result {
    check_offset_and_size(offset, size)?;
    if offset + size > total_size {
        return Err(fs::OUT_OF_RANGE);
    }
    Ok(())
}

/// Checks that a range has no negative numbers and that its end is one too.
#[doc(alias = "CheckOffsetAndSize")]
pub fn check_offset_and_size(offset: i64, size: i64) -> Result {
    if offset < 0 {
        return Err(fs::INVALID_OFFSET);
    }
    if size < 0 {
        return Err(fs::INVALID_SIZE);
    }
    if offset.checked_add(size).is_none() {
        return Err(fs::OUT_OF_RANGE);
    }
    Ok(())
}

/// Like [`check_offset_and_size`], but always fails with `error`.
#[doc(alias = "CheckOffsetAndSizeWithResult")]
pub fn check_offset_and_size_with(offset: i64, size: i64, error: impl Into<Error>) -> Result {
    check_offset_and_size(offset, size).map_err(|_| error.into())
}

/// Lets nobody write to a storage.
#[doc(alias("ReadOnlyStorageAdapter", "ReadOnlyStorageAdapterForBatchRead"))]
#[derive(Clone, Copy, Debug)]
pub struct ReadOnlyStorage<S>(pub S);

impl<S: Storage> Storage for ReadOnlyStorage<S> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.0.read(offset, buffer)
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn flush(&self) -> Result {
        self.0.flush()
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn size(&self) -> Result<i64> {
        self.0.size()
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        self.0.operate_range(output, operation, offset, size, input)
    }
}

/// A storage that can read several ranges at once.
#[doc(alias = "IStorageForBatchRead")]
pub trait StorageForBatchRead: Storage {
    /// Fills the buffers with the ranges that `input` describes.
    fn batch_read(&self, outputs: [&mut [u8]; 7], input: &[u8]) -> Result;
}

impl<S: StorageForBatchRead> StorageForBatchRead for ReadOnlyStorage<S> {
    fn batch_read(&self, _outputs: [&mut [u8]; 7], _input: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }
}
