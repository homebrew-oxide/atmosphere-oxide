// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;

use ams_results::{Result, fs};
use ams_sf::ObjectId;

use crate::{
    CreateOption, Directory, DirectoryEntryType, File, FileSystem, OpenDirectoryMode, OpenMode,
    OperationId, Path, ReadOption, WriteOption, dry_set_size, dry_write, try_box,
};

/// Lets nobody write to a file.
struct ReadOnlyFile(Box<dyn File>);

impl File for ReadOnlyFile {
    fn object_id(&self) -> Option<ObjectId> {
        self.0.object_id()
    }

    fn do_read(&self, offset: i64, buffer: &mut [u8], option: ReadOption) -> Result<usize> {
        self.0.read(offset, buffer, option)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], _option: WriteOption) -> Result {
        dry_write(self, offset, buffer.len(), OpenMode::READ)?;
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE)
    }

    fn do_flush(&self) -> Result {
        Ok(())
    }

    fn do_set_size(&self, _size: i64) -> Result {
        dry_set_size(OpenMode::READ)?;
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE)
    }

    fn do_size(&self) -> Result<i64> {
        self.0.size()
    }

    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        match operation {
            OperationId::INVALIDATE | OperationId::QUERY_RANGE => {
                self.0.operate_range(output, operation, offset, size, input)
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_READ_ONLY_FILE),
        }
    }
}

/// Lets nobody write to a file system.
#[doc(alias("ReadOnlyFileSystemTemplate", "ReadOnlyFileSystemShared"))]
#[derive(Clone, Copy, Debug)]
pub struct ReadOnlyFileSystem<F>(pub F);

impl<F: FileSystem> FileSystem for ReadOnlyFileSystem<F> {
    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        if mode & OpenMode::ALL != OpenMode::READ {
            return Err(fs::INVALID_OPEN_MODE);
        }
        let file = ReadOnlyFile(self.0.open_file(path, mode)?);
        Ok(try_box(
            file,
            fs::ALLOCATION_MEMORY_FAILED_IN_READ_ONLY_FILE_SYSTEM_A,
        )?)
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        self.0.open_directory(path, mode)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        self.0.entry_type(path)
    }

    fn do_commit(&self) -> Result {
        Ok(())
    }

    fn do_create_file(&self, _path: Path<'_>, _size: i64, _option: CreateOption) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE_SYSTEM)
    }

    fn do_delete_file(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE_SYSTEM)
    }

    fn do_create_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE_SYSTEM)
    }

    fn do_delete_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE_SYSTEM)
    }

    fn do_delete_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE_SYSTEM)
    }

    fn do_rename_file(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE_SYSTEM)
    }

    fn do_rename_directory(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE_SYSTEM)
    }

    fn do_clean_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE_SYSTEM)
    }

    fn do_free_space_size(&self, path: Path<'_>) -> Result<i64> {
        self.0.free_space_size(path)
    }

    fn do_total_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Err(fs::UNSUPPORTED_GET_TOTAL_SPACE_SIZE_FOR_READ_ONLY_FILE_SYSTEM)
    }

    fn do_commit_provisionally(&self, _counter: i64) -> Result {
        Err(fs::UNSUPPORTED_COMMIT_PROVISIONALLY_FOR_READ_ONLY_FILE_SYSTEM)
    }
}
