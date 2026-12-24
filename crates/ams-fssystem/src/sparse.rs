// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A storage that leaves out what is not there.

use core::fmt;

use ams_fs::{OperationId, Storage};
use ams_results::{Result, fs};

use crate::bucket_tree::{BucketTree, Offsets};
use crate::indirect::{IndirectEntry, IndirectStorage};
use crate::util::check_query_output;

/// A storage that only has zeros.
#[doc(alias = "SparseStorage::ZeroStorage")]
#[derive(Clone, Copy, Debug)]
struct ZeroStorage;

impl Storage for ZeroStorage {
    fn read(&self, _offset: i64, buffer: &mut [u8]) -> Result {
        buffer.fill(0);
        Ok(())
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ZERO_STORAGE)
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_ZERO_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        Ok(i64::MAX)
    }

    fn operate_range(
        &self,
        _output: &mut [u8],
        _operation: OperationId,
        _offset: i64,
        _size: i64,
        _input: &[u8],
    ) -> Result {
        Ok(())
    }
}

enum Content<T, D> {
    Empty { size: i64 },
    Table(IndirectStorage<T, D, ZeroStorage>),
}

/// A storage whose data has holes. They read as zeros.
///
/// `T` is the storage of the table, `D` has the data.
pub struct SparseStorage<T, D>(Content<T, D>);

impl<T: Storage, D: Storage> SparseStorage<T, D> {
    pub const NODE_SIZE: usize = IndirectStorage::<T, D, ZeroStorage>::NODE_SIZE;

    #[doc(alias("Initialize", "SetDataStorage"))]
    pub const fn new(table: BucketTree<IndirectEntry, T>, data: D) -> Self {
        Self(Content::Table(IndirectStorage::new(
            table,
            data,
            ZeroStorage,
        )))
    }

    /// Makes a storage that is one hole of `size` bytes.
    #[doc(alias = "Initialize")]
    pub const fn empty(size: i64) -> Self {
        Self(Content::Empty { size })
    }
}

impl<T, D> fmt::Debug for SparseStorage<T, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Content::Empty { size } => f
                .debug_struct("SparseStorage")
                .field("size", size)
                .finish_non_exhaustive(),
            Content::Table(storage) => f.debug_tuple("SparseStorage").field(storage).finish(),
        }
    }
}

fn check_empty_range(offset: i64, size: i64, end: i64) -> Result {
    match (Offsets { start: 0, end }).contains_range(offset, size) {
        true => Ok(()),
        false => Err(fs::OUT_OF_RANGE),
    }
}

impl<T: Storage, D: Storage> Storage for SparseStorage<T, D> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        match &self.0 {
            Content::Empty { size } => {
                check_empty_range(offset, buffer.len() as i64, *size)?;
                buffer.fill(0);
                Ok(())
            }
            Content::Table(storage) => storage.read_entries(offset, buffer, false),
        }
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_INDIRECT_STORAGE)
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_INDIRECT_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        match &self.0 {
            Content::Empty { size } => Ok(*size),
            Content::Table(storage) => storage.size(),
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
        let end = match &self.0 {
            Content::Empty { size } => *size,
            Content::Table(storage) => {
                return storage.operate_range(output, operation, offset, size, input);
            }
        };
        match operation {
            OperationId::INVALIDATE => Ok(()),
            OperationId::QUERY_RANGE => {
                check_query_output(output)?;
                match size > 0 {
                    true => check_empty_range(offset, size, end),
                    false => Ok(()),
                }
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_INDIRECT_STORAGE),
        }
    }
}
