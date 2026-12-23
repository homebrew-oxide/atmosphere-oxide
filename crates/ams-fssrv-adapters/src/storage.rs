// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_fs::{OperationId, QueryRangeInfo, Storage, StorageForBatchRead};
use ams_fssrv_sf::{IStorage, IStorageForBatchRead};
use ams_results::{Result, fs};
use ams_sf::{InBuffer, InNonSecureBuffer, OutNonSecureBuffer};

use crate::transfer::{allocate, check_transfer, pieces, retry_for_data_corrupted};

/// Gives clients access to a storage.
pub struct StorageInterfaceAdapter {
    storage: Arc<dyn Storage>,
}

impl StorageInterfaceAdapter {
    pub const fn new(storage: Arc<dyn Storage>) -> Self {
        Self { storage }
    }
}

impl fmt::Debug for StorageInterfaceAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StorageInterfaceAdapter")
            .finish_non_exhaustive()
    }
}

impl IStorage for StorageInterfaceAdapter {
    fn read(&self, offset: i64, mut buffer: OutNonSecureBuffer<'_>, size: i64) -> Result {
        let size = check_transfer(offset, size, buffer.len())?;
        let mut data = allocate(size)?;
        for range in pieces(offset, size, data.len())? {
            let data = &mut data[..range.len()];
            let offset = offset + range.start as i64;
            retry_for_data_corrupted(|| self.storage.read(offset, data))?;
            buffer.skip(range.start).copy_from(data);
        }
        Ok(())
    }

    fn write(&self, offset: i64, buffer: InNonSecureBuffer<'_>, size: i64) -> Result {
        let size = check_transfer(offset, size, buffer.len())?;
        let mut data = allocate(size)?;
        for range in pieces(offset, size, data.len())? {
            let data = &mut data[..range.len()];
            buffer.skip(range.start).copy_to(data);
            self.storage.write(offset + range.start as i64, data)?;
        }
        Ok(())
    }

    fn flush(&self) -> Result {
        self.storage.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        if size < 0 {
            return Err(fs::INVALID_SIZE);
        }
        self.storage.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.storage.size()
    }

    fn operate_range(
        &self,
        operation: OperationId,
        offset: i64,
        size: i64,
    ) -> Result<QueryRangeInfo> {
        match operation {
            OperationId::QUERY_RANGE => self.storage.query_range(offset, size),
            OperationId::INVALIDATE => {
                self.storage.invalidate(offset, size)?;
                Ok(QueryRangeInfo::default())
            }
            _ => Ok(QueryRangeInfo::default()),
        }
    }
}

/// Gives clients access to a storage that can read several ranges at once.
///
/// As in upstream, the command for it is not there yet and fails.
#[derive(Debug)]
pub struct StorageInterfaceAdapterForBatchRead(StorageInterfaceAdapter);

impl StorageInterfaceAdapterForBatchRead {
    pub fn new(storage: Arc<dyn StorageForBatchRead>) -> Self {
        Self(StorageInterfaceAdapter::new(storage))
    }
}

impl IStorageForBatchRead for StorageInterfaceAdapterForBatchRead {
    fn read(&self, offset: i64, buffer: OutNonSecureBuffer<'_>, size: i64) -> Result {
        self.0.read(offset, buffer, size)
    }

    fn write(&self, offset: i64, buffer: InNonSecureBuffer<'_>, size: i64) -> Result {
        self.0.write(offset, buffer, size)
    }

    fn flush(&self) -> Result {
        self.0.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        self.0.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.0.size()
    }

    fn operate_range(
        &self,
        operation: OperationId,
        offset: i64,
        size: i64,
    ) -> Result<QueryRangeInfo> {
        self.0.operate_range(operation, offset, size)
    }

    fn batch_read(
        &self,
        _output0: OutNonSecureBuffer<'_>,
        _output1: OutNonSecureBuffer<'_>,
        _output2: OutNonSecureBuffer<'_>,
        _output3: OutNonSecureBuffer<'_>,
        _output4: OutNonSecureBuffer<'_>,
        _output5: OutNonSecureBuffer<'_>,
        _output6: OutNonSecureBuffer<'_>,
        _input: InBuffer<'_>,
    ) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }
}
