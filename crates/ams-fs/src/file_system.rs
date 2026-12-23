// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;

use ams_results::{Result, fs};
use ams_sf::ObjectId;
use bytemuck::Zeroable;

use crate::{
    CreateOption, DirectoryEntry, DirectoryEntryType, FileTimeStamp, OpenDirectoryMode, OpenMode,
    OperationId, Path, QueryId, QueryRangeInfo, ReadOption, WriteOption,
};

fn check_file_range(offset: i64, size: usize) -> Result {
    let end = i64::try_from(size)
        .ok()
        .and_then(|size| offset.checked_add(size));
    if offset < 0 || end.is_none() {
        return Err(fs::OUT_OF_RANGE);
    }
    Ok(())
}

/// An open file.
///
/// Users call the methods without `do_`, which check the arguments first. Implementations have the
/// others.
#[doc(alias = "IFile")]
pub trait File: Send + Sync {
    /// Reads as much as the file has and returns the number of bytes.
    fn read(&self, offset: i64, buffer: &mut [u8], option: ReadOption) -> Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        check_file_range(offset, buffer.len())?;
        self.do_read(offset, buffer, option)
    }

    /// Fills the whole buffer. Fails if the file ends before.
    #[doc(alias = "ReadFile")]
    fn read_exact(&self, offset: i64, buffer: &mut [u8]) -> Result {
        let count = self.read(offset, buffer, ReadOption::empty())?;
        if count < buffer.len() {
            return Err(fs::OUT_OF_RANGE);
        }
        Ok(())
    }

    fn write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
        if buffer.is_empty() {
            if option.contains(WriteOption::FLUSH) {
                self.flush()?;
            }
            return Ok(());
        }
        check_file_range(offset, buffer.len())?;
        self.do_write(offset, buffer, option)
    }

    fn flush(&self) -> Result {
        self.do_flush()
    }

    fn set_size(&self, size: i64) -> Result {
        if size < 0 {
            return Err(fs::OUT_OF_RANGE);
        }
        self.do_set_size(size)
    }

    #[doc(alias = "GetSize")]
    fn size(&self) -> Result<i64> {
        self.do_size()
    }

    /// Does something with a range that depends on `operation`, like the input and the output.
    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        self.do_operate_range(output, operation, offset, size, input)
    }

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

    /// Returns the object behind this file when a service has it.
    ///
    /// Servers in the middle use it to give their clients the same object ID.
    #[doc(alias = "GetDomainObjectId")]
    fn object_id(&self) -> Option<ObjectId> {
        None
    }

    /// Reads from `offset` on, which is not negative. The buffer is not empty.
    fn do_read(&self, offset: i64, buffer: &mut [u8], option: ReadOption) -> Result<usize>;

    /// Writes to `offset`, which is not negative. The buffer is not empty.
    fn do_write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result;

    fn do_flush(&self) -> Result;

    fn do_set_size(&self, size: i64) -> Result;

    fn do_size(&self) -> Result<i64>;

    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result;
}

macro_rules! forward_file {
    ($($owner:ty),+) => {$(
        impl<T: File + ?Sized> File for $owner {
            fn object_id(&self) -> Option<ObjectId> {
                (**self).object_id()
            }

            fn do_read(&self, offset: i64, buffer: &mut [u8], option: ReadOption) -> Result<usize> {
                (**self).do_read(offset, buffer, option)
            }

            fn do_write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
                (**self).do_write(offset, buffer, option)
            }

            fn do_flush(&self) -> Result {
                (**self).do_flush()
            }

            fn do_set_size(&self, size: i64) -> Result {
                (**self).do_set_size(size)
            }

            fn do_size(&self) -> Result<i64> {
                (**self).do_size()
            }

            fn do_operate_range(
                &self,
                output: &mut [u8],
                operation: OperationId,
                offset: i64,
                size: i64,
                input: &[u8],
            ) -> Result {
                (**self).do_operate_range(output, operation, offset, size, input)
            }
        }
    )+};
}

forward_file!(&T, Box<T>, Arc<T>);

/// Checks a read from a file that was opened with `mode`, and returns how much there is to read.
#[doc(alias = "DryRead")]
pub fn dry_read<F: File + ?Sized>(
    file: &F,
    offset: i64,
    size: usize,
    mode: OpenMode,
) -> Result<usize> {
    if !mode.contains(OpenMode::READ) {
        return Err(fs::READ_NOT_PERMITTED);
    }
    let available = file.do_size()?.checked_sub(offset).unwrap_or(-1);
    if available < 0 {
        return Err(fs::OUT_OF_RANGE);
    }
    Ok(usize::try_from(available).map_or(size, |available| available.min(size)))
}

/// Checks a write to a file that was opened with `mode`, and returns whether it gets longer.
#[doc(alias = "DryWrite")]
pub fn dry_write<F: File + ?Sized>(
    file: &F,
    offset: i64,
    size: usize,
    mode: OpenMode,
) -> Result<bool> {
    if !mode.contains(OpenMode::WRITE) {
        return Err(fs::WRITE_NOT_PERMITTED);
    }
    let needs_append = file.do_size()? < offset.saturating_add_unsigned(size as u64);
    if needs_append && !mode.contains(OpenMode::ALLOW_APPEND) {
        return Err(fs::FILE_EXTENSION_WITHOUT_OPEN_MODE_ALLOW_APPEND);
    }
    Ok(needs_append)
}

/// Checks a change of the size of a file that was opened with `mode`.
#[doc(alias = "DrySetSize")]
pub fn dry_set_size(mode: OpenMode) -> Result {
    if !mode.contains(OpenMode::WRITE) {
        return Err(fs::WRITE_NOT_PERMITTED);
    }
    Ok(())
}

/// An open directory, which gives its entries one after the other.
#[doc(alias = "IDirectory")]
pub trait Directory: Send + Sync {
    /// Reads the next entries and returns their number, which is zero at the end.
    fn read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        if entries.is_empty() {
            return Ok(0);
        }
        self.do_read(entries)
    }

    /// Returns the number of all entries, also of those that were read already.
    #[doc(alias = "GetEntryCount")]
    fn entry_count(&self) -> Result<i64> {
        self.do_entry_count()
    }

    /// Returns the object behind this directory when a service has it.
    #[doc(alias = "GetDomainObjectId")]
    fn object_id(&self) -> Option<ObjectId> {
        None
    }

    /// Reads the next entries. There is room for at least one.
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize>;

    fn do_entry_count(&self) -> Result<i64>;
}

/// Files and directories.
///
/// Users call the methods without `do_`, which check the arguments first. Implementations have the
/// others. Open files and directories keep alive what they need, so they can outlive the file
/// system object.
#[doc(alias = "IFileSystem")]
pub trait FileSystem: Send + Sync {
    fn create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result {
        if size < 0 {
            return Err(fs::OUT_OF_RANGE);
        }
        self.do_create_file(path, size, option)
    }

    fn delete_file(&self, path: Path<'_>) -> Result {
        self.do_delete_file(path)
    }

    fn create_directory(&self, path: Path<'_>) -> Result {
        self.do_create_directory(path)
    }

    /// Deletes an empty directory.
    fn delete_directory(&self, path: Path<'_>) -> Result {
        self.do_delete_directory(path)
    }

    fn delete_directory_recursively(&self, path: Path<'_>) -> Result {
        self.do_delete_directory_recursively(path)
    }

    fn rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.do_rename_file(old_path, new_path)
    }

    fn rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        self.do_rename_directory(old_path, new_path)
    }

    #[doc(alias = "GetEntryType")]
    fn entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        self.do_entry_type(path)
    }

    fn open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        if !mode.intersects(OpenMode::READ_WRITE) || !OpenMode::ALL.contains(mode) {
            return Err(fs::INVALID_OPEN_MODE);
        }
        self.do_open_file(path, mode)
    }

    fn open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        const ALLOWED: OpenDirectoryMode =
            OpenDirectoryMode::ALL.union(OpenDirectoryMode::NOT_REQUIRE_FILE_SIZE);
        if !mode.intersects(OpenDirectoryMode::ALL) || !ALLOWED.contains(mode) {
            return Err(fs::INVALID_OPEN_MODE);
        }
        self.do_open_directory(path, mode)
    }

    /// Makes all changes permanent. Only save data need this.
    fn commit(&self) -> Result {
        self.do_commit()
    }

    #[doc(alias = "GetFreeSpaceSize")]
    fn free_space_size(&self, path: Path<'_>) -> Result<i64> {
        self.do_free_space_size(path)
    }

    #[doc(alias = "GetTotalSpaceSize")]
    fn total_space_size(&self, path: Path<'_>) -> Result<i64> {
        self.do_total_space_size(path)
    }

    /// Deletes everything in a directory.
    fn clean_directory_recursively(&self, path: Path<'_>) -> Result {
        self.do_clean_directory_recursively(path)
    }

    #[doc(alias = "GetFileTimeStampRaw")]
    fn file_time_stamp(&self, path: Path<'_>) -> Result<FileTimeStamp> {
        self.do_file_time_stamp(path)
    }

    /// Does something with an entry that depends on `query`, like the input and the output.
    fn query_entry(
        &self,
        output: &mut [u8],
        input: &[u8],
        query: QueryId,
        path: Path<'_>,
    ) -> Result {
        self.do_query_entry(output, input, query, path)
    }

    /// Commits so that the change still can be undone. Services do not have this command.
    fn commit_provisionally(&self, counter: i64) -> Result {
        self.do_commit_provisionally(counter)
    }

    /// Goes back to the last commit. Services do not have this command.
    fn rollback(&self) -> Result {
        self.do_rollback()
    }

    /// Writes what is cached. Services do not have this command.
    fn flush(&self) -> Result {
        self.do_flush()
    }

    fn do_create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result;

    fn do_delete_file(&self, path: Path<'_>) -> Result;

    fn do_create_directory(&self, path: Path<'_>) -> Result;

    fn do_delete_directory(&self, path: Path<'_>) -> Result;

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result;

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result;

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result;

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType>;

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>>;

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>>;

    fn do_commit(&self) -> Result;

    fn do_free_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_total_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result;

    fn do_file_time_stamp(&self, _path: Path<'_>) -> Result<FileTimeStamp> {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_query_entry(
        &self,
        _output: &mut [u8],
        _input: &[u8],
        _query: QueryId,
        _path: Path<'_>,
    ) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_commit_provisionally(&self, _counter: i64) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_rollback(&self) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_flush(&self) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }
}

macro_rules! forward_file_system {
    ($($owner:ty),+) => {$(
        impl<T: FileSystem + ?Sized> FileSystem for $owner {
            fn do_create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result {
                (**self).do_create_file(path, size, option)
            }

            fn do_delete_file(&self, path: Path<'_>) -> Result {
                (**self).do_delete_file(path)
            }

            fn do_create_directory(&self, path: Path<'_>) -> Result {
                (**self).do_create_directory(path)
            }

            fn do_delete_directory(&self, path: Path<'_>) -> Result {
                (**self).do_delete_directory(path)
            }

            fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
                (**self).do_delete_directory_recursively(path)
            }

            fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
                (**self).do_rename_file(old_path, new_path)
            }

            fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
                (**self).do_rename_directory(old_path, new_path)
            }

            fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
                (**self).do_entry_type(path)
            }

            fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
                (**self).do_open_file(path, mode)
            }

            fn do_open_directory(
                &self,
                path: Path<'_>,
                mode: OpenDirectoryMode,
            ) -> Result<Box<dyn Directory>> {
                (**self).do_open_directory(path, mode)
            }

            fn do_commit(&self) -> Result {
                (**self).do_commit()
            }

            fn do_free_space_size(&self, path: Path<'_>) -> Result<i64> {
                (**self).do_free_space_size(path)
            }

            fn do_total_space_size(&self, path: Path<'_>) -> Result<i64> {
                (**self).do_total_space_size(path)
            }

            fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
                (**self).do_clean_directory_recursively(path)
            }

            fn do_file_time_stamp(&self, path: Path<'_>) -> Result<FileTimeStamp> {
                (**self).do_file_time_stamp(path)
            }

            fn do_query_entry(
                &self,
                output: &mut [u8],
                input: &[u8],
                query: QueryId,
                path: Path<'_>,
            ) -> Result {
                (**self).do_query_entry(output, input, query, path)
            }

            fn do_commit_provisionally(&self, counter: i64) -> Result {
                (**self).do_commit_provisionally(counter)
            }

            fn do_rollback(&self) -> Result {
                (**self).do_rollback()
            }

            fn do_flush(&self) -> Result {
                (**self).do_flush()
            }
        }
    )+};
}

forward_file_system!(&T, Box<T>, Arc<T>);
