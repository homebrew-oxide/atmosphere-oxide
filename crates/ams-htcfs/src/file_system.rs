// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::vec::Vec;

use ams_fs::path::ENTRY_NAME_LENGTH_MAX;
use ams_fs::{
    CreateOption, Directory, DirectoryEntry, DirectoryEntryType, File, FileSystem, FileTimeStamp,
    OpenDirectoryMode, OpenMode, OperationId, Path, QueryRangeInfo, ReadOption, WriteOption,
    try_box,
};
use ams_results::{Result, fs};

use crate::client::{Client, OpenDirectory, OpenFile};

/// How many entries of a directory are read at once to delete them.
const BATCH_SIZE: usize = 4;

/// A directory of the computer as a file system.
#[derive(Debug)]
pub struct HostFileSystem {
    client: &'static Client,
    root: Vec<u8>,
    is_case_sensitive: bool,
}

impl HostFileSystem {
    /// Uses `root`, which has no separator at the end, like `C:/data`.
    ///
    /// # Errors
    ///
    /// Fails if the path is too long, or if there is no memory.
    pub fn new(client: &'static Client, root: &[u8], is_case_sensitive: bool) -> Result<Self> {
        Ok(Self {
            client,
            root: join(root, &[])?,
            is_case_sensitive,
        })
    }

    fn path(&self, path: Path<'_>) -> Result<Vec<u8>> {
        join(&self.root, path.as_bytes())
    }
}

fn join(root: &[u8], path: &[u8]) -> Result<Vec<u8>> {
    let mut joined = Vec::new();
    joined
        .try_reserve_exact(root.len() + path.len())
        .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
    joined.extend_from_slice(root);
    joined.extend_from_slice(path);
    match joined.len() {
        ..=ENTRY_NAME_LENGTH_MAX => Ok(joined),
        _ => Err(fs::TOO_LONG_PATH),
    }
}

impl FileSystem for HostFileSystem {
    fn do_create_file(&self, path: Path<'_>, size: i64, _: CreateOption) -> Result {
        self.client
            .create_file(&self.path(path)?, size, self.is_case_sensitive)
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        self.client
            .delete_file(&self.path(path)?, self.is_case_sensitive)
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        self.client
            .create_directory(&self.path(path)?, self.is_case_sensitive)
    }

    fn do_delete_directory(&self, path: Path<'_>) -> Result {
        self.client
            .delete_directory(&self.path(path)?, false, self.is_case_sensitive)
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        self.client
            .delete_directory(&self.path(path)?, true, self.is_case_sensitive)
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        let (old, new) = (self.path(old_path)?, self.path(new_path)?);
        self.client.rename_file(&old, &new, self.is_case_sensitive)
    }

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        let (old, new) = (self.path(old_path)?, self.path(new_path)?);
        self.client
            .rename_directory(&old, &new, self.is_case_sensitive)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        self.client
            .entry_type(&self.path(path)?, self.is_case_sensitive)
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        let path = self.path(path)?;
        let file = self.client.open_file(&path, mode, self.is_case_sensitive)?;
        Ok(try_box(file, fs::ALLOCATION_MEMORY_FAILED_NEW)?)
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        let path = self.path(path)?;
        let directory = self
            .client
            .open_directory(&path, mode, self.is_case_sensitive)?;
        Ok(try_box(directory, fs::ALLOCATION_MEMORY_FAILED_NEW)?)
    }

    /// The computer does this with every change.
    fn do_commit(&self) -> Result {
        Ok(())
    }

    fn do_free_space_size(&self, path: Path<'_>) -> Result<i64> {
        Ok(self.client.disk_space(&self.path(path)?)?.free)
    }

    fn do_total_space_size(&self, path: Path<'_>) -> Result<i64> {
        Ok(self.client.disk_space(&self.path(path)?)?.total)
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
        let path = self.path(path)?;
        let mode = OpenDirectoryMode::ALL | OpenDirectoryMode::NOT_REQUIRE_FILE_SIZE;
        let mut entries = [DirectoryEntry::default(); BATCH_SIZE];
        loop {
            // The entries that are left can change their places, so this starts again every time.
            let directory = self
                .client
                .open_directory(&path, mode, self.is_case_sensitive)?;
            let count = Directory::read(&directory, &mut entries)?;
            drop(directory);
            if count == 0 {
                return Ok(());
            }
            for entry in &entries[..count] {
                let path = join(&join(&path, b"/")?, entry.name())?;
                match entry.entry_type() {
                    DirectoryEntryType::DIRECTORY => {
                        self.client
                            .delete_directory(&path, true, self.is_case_sensitive)?;
                    }
                    _ => self.client.delete_file(&path, self.is_case_sensitive)?,
                }
            }
        }
    }

    fn do_file_time_stamp(&self, path: Path<'_>) -> Result<FileTimeStamp> {
        let path = self.path(path)?;
        let times = self.client.time_stamps(&path, self.is_case_sensitive)?;
        let [create, modify, access] = [times.create, times.modify, times.access];
        Ok(FileTimeStamp::new(
            create as i64,
            modify as i64,
            access as i64,
            false,
        ))
    }
}

impl File for OpenFile {
    fn do_read(&self, offset: i64, buffer: &mut [u8], _: ReadOption) -> Result<usize> {
        self.read_with(offset, buffer.len(), &mut |at, data| {
            buffer[at..][..data.len()].copy_from_slice(data);
        })
    }

    fn do_write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
        self.write_with(offset, buffer.len(), option, &mut |at, data| {
            data.copy_from_slice(&buffer[at..][..data.len()]);
        })
    }

    fn do_flush(&self) -> Result {
        self.flush()
    }

    fn do_set_size(&self, size: i64) -> Result {
        self.set_size(size)
    }

    fn do_size(&self) -> Result<i64> {
        self.size()
    }

    /// Like for files of a computer that runs the program itself.
    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        _: i64,
        _: i64,
        _: &[u8],
    ) -> Result {
        match operation {
            OperationId::INVALIDATE => Ok(()),
            OperationId::QUERY_RANGE if output.is_empty() => Err(fs::NULLPTR_ARGUMENT),
            OperationId::QUERY_RANGE if output.len() != size_of::<QueryRangeInfo>() => {
                Err(fs::INVALID_SIZE)
            }
            OperationId::QUERY_RANGE => {
                output.fill(0);
                Ok(())
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_TM_FILE_SYSTEM_FILE),
        }
    }
}

impl Directory for OpenDirectory {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        let count = entries.len();
        let bytes: &mut [u8] = bytemuck::cast_slice_mut(entries);
        self.read_with(count, &mut |at, data| {
            bytes[at..][..data.len()].copy_from_slice(data);
        })
    }

    fn do_entry_count(&self) -> Result<i64> {
        self.entry_count()
    }
}
