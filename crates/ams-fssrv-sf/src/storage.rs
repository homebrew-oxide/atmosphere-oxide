// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::{OperationId, QueryRangeInfo};
use ams_sf::{InBuffer, InNonSecureBuffer, OutNonSecureBuffer, Result, interface};

interface! {
    /// Bytes at fixed offsets.
    pub trait IStorage(0xC4D2_CAEB) => StorageClient {
        [0] fn read(&self, offset: i64, buffer: OutNonSecureBuffer<'_>, size: i64) -> Result;
        [1] fn write(&self, offset: i64, buffer: InNonSecureBuffer<'_>, size: i64) -> Result;
        [2] fn flush(&self) -> Result;
        [3] fn set_size(&self, size: i64) -> Result;
        #[doc(alias = "GetSize")]
        [4] fn size(&self) -> Result<i64>;
        /// The result only has a meaning for [`OperationId::QUERY_RANGE`].
        [5, V4_0_0..] fn operate_range(&self, operation: OperationId, offset: i64, size: i64)
            -> Result<QueryRangeInfo>;
    }
}

interface! {
    /// A storage that can read several ranges at once.
    pub trait IStorageForBatchRead(0xCD2D_5606) => StorageForBatchReadClient {
        [0] fn read(&self, offset: i64, buffer: OutNonSecureBuffer<'_>, size: i64) -> Result;
        [1] fn write(&self, offset: i64, buffer: InNonSecureBuffer<'_>, size: i64) -> Result;
        [2] fn flush(&self) -> Result;
        [3] fn set_size(&self, size: i64) -> Result;
        #[doc(alias = "GetSize")]
        [4] fn size(&self) -> Result<i64>;
        [5] fn operate_range(&self, operation: OperationId, offset: i64, size: i64)
            -> Result<QueryRangeInfo>;
        [10] fn batch_read(
            &self,
            output0: OutNonSecureBuffer<'_>,
            output1: OutNonSecureBuffer<'_>,
            output2: OutNonSecureBuffer<'_>,
            output3: OutNonSecureBuffer<'_>,
            output4: OutNonSecureBuffer<'_>,
            output5: OutNonSecureBuffer<'_>,
            output6: OutNonSecureBuffer<'_>,
            input: InBuffer<'_>,
        ) -> Result;
    }
}
