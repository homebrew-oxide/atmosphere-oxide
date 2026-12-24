// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! File systems and storages where one operation fails.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ams_fs::*;
use ams_results::{Error, Result, fs};

pub const FAULT: Error = fs::SD_CARD_NOT_PRESENT;

/// Counts down to the operation that fails. Its clones share the count.
#[derive(Clone)]
pub struct Fault(Arc<AtomicUsize>);

impl Fault {
    /// Lets the operation with this index fail, and all after it.
    pub fn at(index: usize) -> Self {
        Self(Arc::new(AtomicUsize::new(index)))
    }

    pub fn check(&self) -> Result {
        let update = |left: usize| left.checked_sub(1);
        match self
            .0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, update)
        {
            Ok(_) => Ok(()),
            Err(_) => Err(FAULT),
        }
    }

    pub fn has_happened(&self) -> bool {
        self.0.load(Ordering::Relaxed) == 0
    }
}

pub struct Faulty<T>(pub T, pub Fault);

impl<T: FileSystem> FileSystem for Faulty<T> {
    fn do_create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result {
        self.1.check()?;
        self.0.do_create_file(path, size, option)
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        self.1.check()?;
        self.0.do_delete_file(path)
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        self.1.check()?;
        self.0.do_create_directory(path)
    }

    fn do_delete_directory(&self, path: Path<'_>) -> Result {
        self.1.check()?;
        self.0.do_delete_directory(path)
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        self.1.check()?;
        self.0.do_delete_directory_recursively(path)
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.1.check()?;
        self.0.do_rename_file(old_path, new_path)
    }

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.1.check()?;
        self.0.do_rename_directory(old_path, new_path)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        self.1.check()?;
        self.0.do_entry_type(path)
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        self.1.check()?;
        let file = self.0.do_open_file(path, mode)?;
        Ok(Box::new(Faulty(file, self.1.clone())))
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        self.1.check()?;
        let directory = self.0.do_open_directory(path, mode)?;
        Ok(Box::new(Faulty(directory, self.1.clone())))
    }

    fn do_commit(&self) -> Result {
        self.1.check()?;
        self.0.do_commit()
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
        self.1.check()?;
        self.0.do_clean_directory_recursively(path)
    }
}

impl Directory for Faulty<Box<dyn Directory>> {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        self.1.check()?;
        self.0.do_read(entries)
    }

    fn do_entry_count(&self) -> Result<i64> {
        self.1.check()?;
        self.0.do_entry_count()
    }
}

impl File for Faulty<Box<dyn File>> {
    fn do_read(&self, offset: i64, buffer: &mut [u8], option: ReadOption) -> Result<usize> {
        self.1.check()?;
        self.0.do_read(offset, buffer, option)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
        self.1.check()?;
        self.0.do_write(offset, buffer, option)
    }

    fn do_flush(&self) -> Result {
        self.1.check()?;
        self.0.do_flush()
    }

    fn do_set_size(&self, size: i64) -> Result {
        self.1.check()?;
        self.0.do_set_size(size)
    }

    fn do_size(&self) -> Result<i64> {
        self.1.check()?;
        self.0.do_size()
    }

    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        self.1.check()?;
        self.0
            .do_operate_range(output, operation, offset, size, input)
    }
}

impl<T: Storage> Storage for Faulty<T> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.1.check()?;
        self.0.read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.1.check()?;
        self.0.write(offset, buffer)
    }

    fn flush(&self) -> Result {
        self.1.check()?;
        self.0.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        self.1.check()?;
        self.0.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.1.check()?;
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
        self.1.check()?;
        self.0.operate_range(output, operation, offset, size, input)
    }
}
