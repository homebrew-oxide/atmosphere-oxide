// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use core::fmt;
use core::sync::atomic::{AtomicI64, Ordering};

use ams_results::{Result, fs};

use crate::{
    File, FileSystem, OpenMode, OperationId, Path, QueryRangeInfo, ReadOption, Storage,
    WriteOption, check_access_range, check_offset_and_size,
};

/// The size of the file is not known yet.
const UNKNOWN_SIZE: i64 = -1;

/// The bytes of a file as a storage.
///
/// The file can be a `Box`, an [`Arc`](alloc::sync::Arc) or a reference. The storage asks for the
/// size of the file only once, so nobody else should change it. Writes cannot make the file longer.
pub struct FileStorage<F = Box<dyn File>> {
    file: F,
    size: AtomicI64,
}

impl<F: File> FileStorage<F> {
    pub const fn new(file: F) -> Self {
        Self {
            file,
            size: AtomicI64::new(UNKNOWN_SIZE),
        }
    }

    #[doc(alias = "UpdateSize")]
    fn known_size(&self) -> Result<i64> {
        match self.size.load(Ordering::Relaxed) {
            UNKNOWN_SIZE => {
                let size = self.file.size()?;
                self.size.store(size, Ordering::Relaxed);
                Ok(size)
            }
            size => Ok(size),
        }
    }
}

impl FileStorage {
    #[doc(alias = "FileStorageBasedFileSystem")]
    pub fn open(file_system: &dyn FileSystem, path: Path<'_>, mode: OpenMode) -> Result<Self> {
        Ok(Self::new(file_system.open_file(path, mode)?))
    }
}

impl<F> fmt::Debug for FileStorage<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileStorage").finish_non_exhaustive()
    }
}

impl<F: File> Storage for FileStorage<F> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_access_range(offset, buffer.len() as i64, self.known_size()?)?;
        let count = self.file.read(offset, buffer, ReadOption::empty())?;
        if count < buffer.len() {
            // Someone made the file shorter.
            return Err(fs::OUT_OF_RANGE);
        }
        Ok(())
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_access_range(offset, buffer.len() as i64, self.known_size()?)?;
        self.file.write(offset, buffer, WriteOption::empty())
    }

    fn flush(&self) -> Result {
        self.file.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        let result = self.file.set_size(size);
        self.size.store(UNKNOWN_SIZE, Ordering::Relaxed);
        result
    }

    fn size(&self) -> Result<i64> {
        self.known_size()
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
            OperationId::INVALIDATE => self.file.invalidate(offset, size),
            OperationId::QUERY_RANGE if size == 0 => {
                if output.len() != size_of::<QueryRangeInfo>() {
                    return Err(fs::INVALID_SIZE);
                }
                output.fill(0);
                Ok(())
            }
            OperationId::QUERY_RANGE => {
                self.known_size()?;
                check_offset_and_size(offset, size)?;
                self.file
                    .operate_range(output, operation, offset, size, input)
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_FILE_STORAGE),
        }
    }
}
