// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::Mutex;
use ams_results::{Result, fs};

use crate::{OperationId, QueryRangeInfo, Storage, check_access_range};

/// A storage in memory.
///
/// `T` is what holds the bytes, for example an array, a `Vec<u8>` or a `&'static mut [u8]`.
#[derive(Debug)]
pub struct MemoryStorage<T> {
    size: i64,
    bytes: Mutex<T>,
}

impl<T: AsRef<[u8]> + AsMut<[u8]>> MemoryStorage<T> {
    pub fn new(bytes: T) -> Self {
        Self {
            size: bytes.as_ref().len() as i64,
            bytes: Mutex::new(bytes),
        }
    }

    pub fn into_inner(self) -> T {
        self.bytes.into_inner()
    }
}

/// Checks the arguments of an operation on a storage that is only memory.
pub(crate) fn operate_memory_range(output: &mut [u8], operation: OperationId) -> Result {
    match operation {
        OperationId::INVALIDATE => Ok(()),
        OperationId::QUERY_RANGE => {
            if output.len() != size_of::<QueryRangeInfo>() {
                return Err(fs::INVALID_SIZE);
            }
            output.fill(0);
            Ok(())
        }
        _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_MEMORY_STORAGE),
    }
}

impl<T: AsRef<[u8]> + AsMut<[u8]> + Send> Storage for MemoryStorage<T> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_access_range(offset, buffer.len() as i64, self.size)?;
        let offset = offset as usize;
        buffer.copy_from_slice(&self.bytes.lock().as_ref()[offset..offset + buffer.len()]);
        Ok(())
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_access_range(offset, buffer.len() as i64, self.size)?;
        let offset = offset as usize;
        self.bytes.lock().as_mut()[offset..offset + buffer.len()].copy_from_slice(buffer);
        Ok(())
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_MEMORY_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        Ok(self.size)
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        _offset: i64,
        _size: i64,
        _input: &[u8],
    ) -> Result {
        operate_memory_range(output, operation)
    }
}
