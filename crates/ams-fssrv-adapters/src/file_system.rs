// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::path::is_sub_path;
use ams_fs::{
    CreateOption, Directory, DirectoryEntry, DirectoryEntryType, File, FileSystem, FileTimeStamp,
    OpenDirectoryMode, OpenMode, OperationId, Path, PathBuf, PathFlags, QueryId, QueryRangeInfo,
    ReadOption, WriteOption, try_buffer,
};
use ams_fssrv_sf::{IDirectory, IFile, IFileSystem, Path as EncodedPath};
use ams_results::{Result, fs};
use ams_sf::{
    InNonSecureBuffer, InStruct, Object, ObjectPool, ObjectWithId, OutBuffer, OutNonSecureBuffer,
};
use bytemuck::Zeroable;

use crate::transfer::{allocate, check_transfer, pieces, retry_for_data_corrupted};

/// How many entries of a directory are read at once.
const ENTRIES_PER_PIECE: usize = 0x40;

/// Gives clients access to an open file.
pub struct FileInterfaceAdapter {
    file: Box<dyn File>,
    allow_all_operations: bool,
    /// Lives as long as the file, as clients can close the file system first.
    _file_system: Arc<dyn FileSystem>,
}

impl fmt::Debug for FileInterfaceAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileInterfaceAdapter")
            .field("allow_all_operations", &self.allow_all_operations)
            .finish_non_exhaustive()
    }
}

impl IFile for FileInterfaceAdapter {
    fn read(
        &self,
        offset: i64,
        mut buffer: OutNonSecureBuffer<'_>,
        size: i64,
        option: ReadOption,
    ) -> Result<i64> {
        let size = check_transfer(offset, size, buffer.len())?;
        let mut data = allocate(size)?;
        let mut total = 0;
        for range in pieces(offset, size, data.len())? {
            let data = &mut data[..range.len()];
            let offset = offset + range.start as i64;
            let count = retry_for_data_corrupted(|| self.file.read(offset, data, option))?;
            buffer.skip(range.start).copy_from(&data[..count]);
            total += count;
            if count < data.len() {
                break;
            }
        }
        Ok(total as i64)
    }

    fn write(
        &self,
        offset: i64,
        buffer: InNonSecureBuffer<'_>,
        size: i64,
        option: WriteOption,
    ) -> Result {
        let size = check_transfer(offset, size, buffer.len())?;
        let mut data = allocate(size)?;
        for range in pieces(offset, size, data.len())? {
            let data = &mut data[..range.len()];
            buffer.skip(range.start).copy_to(data);
            let option = match range.end == size {
                true => option,
                false => option - WriteOption::FLUSH,
            };
            self.file.write(offset + range.start as i64, data, option)?;
        }
        Ok(())
    }

    fn flush(&self) -> Result {
        self.file.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        if size < 0 {
            return Err(fs::INVALID_SIZE);
        }
        self.file.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        retry_for_data_corrupted(|| self.file.size())
    }

    fn operate_range(
        &self,
        operation: OperationId,
        offset: i64,
        size: i64,
    ) -> Result<QueryRangeInfo> {
        match operation {
            OperationId::QUERY_RANGE => self.file.query_range(offset, size),
            OperationId::INVALIDATE => {
                self.file.invalidate(offset, size)?;
                Ok(QueryRangeInfo::default())
            }
            _ => Ok(QueryRangeInfo::default()),
        }
    }

    fn operate_range_with_buffer(
        &self,
        output: OutNonSecureBuffer<'_>,
        input: InNonSecureBuffer<'_>,
        operation: OperationId,
        offset: i64,
        size: i64,
    ) -> Result {
        match operation {
            OperationId::QUERY_UNPREPARED_RANGE
            | OperationId::QUERY_LAZY_LOAD_COMPLETION_RATE
            | OperationId::SET_LAZY_LOAD_PRIORITY => {}
            _ if self.allow_all_operations => {}
            _ => return Err(fs::PERMISSION_DENIED.into()),
        }
        with_buffers(output, input, |output, input| {
            self.file
                .operate_range(output, operation, offset, size, input)
        })
    }
}

/// Gives clients access to an open directory.
pub struct DirectoryInterfaceAdapter {
    directory: Box<dyn Directory>,
    /// Lives as long as the directory, as clients can close the file system first.
    _file_system: Arc<dyn FileSystem>,
}

impl fmt::Debug for DirectoryInterfaceAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectoryInterfaceAdapter")
            .finish_non_exhaustive()
    }
}

impl IDirectory for DirectoryInterfaceAdapter {
    fn read(&self, mut entries: OutBuffer<'_>) -> Result<i64> {
        let count = entries.len() / size_of::<DirectoryEntry>();
        let mut data = Vec::new();
        data.try_reserve_exact(count.min(ENTRIES_PER_PIECE))
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED)?;
        data.resize(count.min(ENTRIES_PER_PIECE), DirectoryEntry::zeroed());

        let mut total = 0;
        while total < count {
            let limit = data.len().min(count - total);
            let data = &mut data[..limit];
            let count = retry_for_data_corrupted(|| self.directory.read(data))?;
            entries
                .skip(total * size_of::<DirectoryEntry>())
                .copy_from(bytemuck::cast_slice(&data[..count]));
            total += count;
            if count < limit {
                break;
            }
        }
        Ok(total as i64)
    }

    fn entry_count(&self) -> Result<i64> {
        self.directory.entry_count()
    }
}

/// Runs an operation with copies of the buffers of a client.
fn with_buffers(
    mut output: OutNonSecureBuffer<'_>,
    input: InNonSecureBuffer<'_>,
    operation: impl FnOnce(&mut [u8], &[u8]) -> Result,
) -> Result {
    let mut input_data = try_buffer(input.len(), fs::ALLOCATION_MEMORY_FAILED)?;
    let mut output_data = try_buffer(output.len(), fs::ALLOCATION_MEMORY_FAILED)?;
    input.copy_to(&mut input_data);
    operation(&mut output_data, &input_data)?;
    output.copy_from(&output_data);
    Ok(())
}

/// Has memory for the files and directories that clients open.
pub trait FileSystemObjectFactory: Sync {
    /// Returns `None` if there are too many open files.
    fn create_file(&'static self, file: FileInterfaceAdapter) -> Option<Object<dyn IFile>>;

    /// Returns `None` if there are too many open directories.
    fn create_directory(
        &'static self,
        directory: DirectoryInterfaceAdapter,
    ) -> Option<Object<dyn IDirectory>>;
}

/// Memory for the files and directories that clients have open at the same time.
#[derive(Debug, Default)]
pub struct FileSystemObjectPools<const FILES: usize, const DIRECTORIES: usize> {
    files: ObjectPool<FileInterfaceAdapter, FILES>,
    directories: ObjectPool<DirectoryInterfaceAdapter, DIRECTORIES>,
}

impl<const FILES: usize, const DIRECTORIES: usize> FileSystemObjectPools<FILES, DIRECTORIES> {
    pub const fn new() -> Self {
        Self {
            files: ObjectPool::new(),
            directories: ObjectPool::new(),
        }
    }
}

impl<const FILES: usize, const DIRECTORIES: usize> FileSystemObjectFactory
    for FileSystemObjectPools<FILES, DIRECTORIES>
{
    fn create_file(&'static self, file: FileInterfaceAdapter) -> Option<Object<dyn IFile>> {
        self.files.insert(file)
    }

    fn create_directory(
        &'static self,
        directory: DirectoryInterfaceAdapter,
    ) -> Option<Object<dyn IDirectory>> {
        self.directories.insert(directory)
    }
}

/// Gives clients access to a file system.
pub struct FileSystemInterfaceAdapter {
    file_system: Arc<dyn FileSystem>,
    objects: &'static dyn FileSystemObjectFactory,
    path_flags: PathFlags,
    allow_all_operations: bool,
    keeps_object_ids: bool,
}

impl FileSystemInterfaceAdapter {
    /// Clients can use paths with a slash at the start, and operations that harm nobody.
    pub const fn new(
        file_system: Arc<dyn FileSystem>,
        objects: &'static dyn FileSystemObjectFactory,
    ) -> Self {
        Self {
            file_system,
            objects,
            path_flags: PathFlags::empty(),
            allow_all_operations: false,
            keeps_object_ids: false,
        }
    }

    /// Allows other kinds of paths.
    #[must_use]
    pub const fn with_path_flags(mut self, flags: PathFlags) -> Self {
        self.path_flags = flags;
        self
    }

    /// Allows all operations on ranges and entries, not only those that are for everyone.
    #[must_use]
    pub const fn with_all_operations(mut self) -> Self {
        self.allow_all_operations = true;
        self
    }

    /// Gives files and directories the IDs that they have in the domain of the service below.
    ///
    /// Servers between a service and its clients need this.
    #[doc(alias = "is_mitm_interface")]
    #[must_use]
    pub const fn with_object_ids(mut self) -> Self {
        self.keeps_object_ids = true;
        self
    }

    #[doc(alias = "SetUpPath")]
    fn path(&self, path: &InStruct<'_, EncodedPath>) -> Result<PathBuf> {
        let path = path.read();
        if self.path_flags.contains(PathFlags::WINDOWS_PATH) {
            PathBuf::with_replaced_unc(path.as_bytes(), self.path_flags)
        } else {
            PathBuf::new(path.as_bytes(), self.path_flags)
        }
    }
}

impl fmt::Debug for FileSystemInterfaceAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileSystemInterfaceAdapter")
            .field("path_flags", &self.path_flags)
            .field("allow_all_operations", &self.allow_all_operations)
            .field("keeps_object_ids", &self.keeps_object_ids)
            .finish_non_exhaustive()
    }
}

impl IFileSystem for FileSystemInterfaceAdapter {
    fn create_file(
        &self,
        path: InStruct<'_, EncodedPath>,
        size: i64,
        option: CreateOption,
    ) -> Result {
        if size < 0 {
            return Err(fs::INVALID_SIZE);
        }
        let path = self.path(&path)?;
        self.file_system.create_file(path.as_path(), size, option)
    }

    fn delete_file(&self, path: InStruct<'_, EncodedPath>) -> Result {
        let path = self.path(&path)?;
        self.file_system.delete_file(path.as_path())
    }

    fn create_directory(&self, path: InStruct<'_, EncodedPath>) -> Result {
        let path = self.path(&path)?;
        if path.as_path() == Path::ROOT {
            return Err(fs::PATH_ALREADY_EXISTS);
        }
        self.file_system.create_directory(path.as_path())
    }

    fn delete_directory(&self, path: InStruct<'_, EncodedPath>) -> Result {
        let path = self.path(&path)?;
        if path.as_path() == Path::ROOT {
            return Err(fs::DIRECTORY_NOT_DELETABLE);
        }
        self.file_system.delete_directory(path.as_path())
    }

    fn delete_directory_recursively(&self, path: InStruct<'_, EncodedPath>) -> Result {
        let path = self.path(&path)?;
        if path.as_path() == Path::ROOT {
            return Err(fs::DIRECTORY_NOT_DELETABLE);
        }
        self.file_system
            .delete_directory_recursively(path.as_path())
    }

    fn rename_file(
        &self,
        old_path: InStruct<'_, EncodedPath>,
        new_path: InStruct<'_, EncodedPath>,
    ) -> Result {
        let old_path = self.path(&old_path)?;
        let new_path = self.path(&new_path)?;
        self.file_system
            .rename_file(old_path.as_path(), new_path.as_path())
    }

    fn rename_directory(
        &self,
        old_path: InStruct<'_, EncodedPath>,
        new_path: InStruct<'_, EncodedPath>,
    ) -> Result {
        let old_path = self.path(&old_path)?;
        let new_path = self.path(&new_path)?;
        if is_sub_path(old_path.as_path().as_bytes(), new_path.as_path().as_bytes()) {
            return Err(fs::DIRECTORY_NOT_RENAMABLE);
        }
        self.file_system
            .rename_directory(old_path.as_path(), new_path.as_path())
    }

    fn entry_type(&self, path: InStruct<'_, EncodedPath>) -> Result<DirectoryEntryType> {
        let path = self.path(&path)?;
        self.file_system.entry_type(path.as_path())
    }

    fn open_file(
        &self,
        path: InStruct<'_, EncodedPath>,
        mode: OpenMode,
    ) -> Result<ObjectWithId<dyn IFile>> {
        let path = self.path(&path)?;
        let file = retry_for_data_corrupted(|| self.file_system.open_file(path.as_path(), mode))?;
        let id = file.object_id().filter(|_| self.keeps_object_ids);
        let file = self
            .objects
            .create_file(FileInterfaceAdapter {
                file,
                allow_all_operations: self.allow_all_operations,
                _file_system: self.file_system.clone(),
            })
            .ok_or(fs::ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_INTERFACE_ADAPTER_A)?;
        Ok(ObjectWithId(file, id))
    }

    fn open_directory(
        &self,
        path: InStruct<'_, EncodedPath>,
        mode: OpenDirectoryMode,
    ) -> Result<ObjectWithId<dyn IDirectory>> {
        let path = self.path(&path)?;
        let directory =
            retry_for_data_corrupted(|| self.file_system.open_directory(path.as_path(), mode))?;
        let id = directory.object_id().filter(|_| self.keeps_object_ids);
        let directory = self
            .objects
            .create_directory(DirectoryInterfaceAdapter {
                directory,
                _file_system: self.file_system.clone(),
            })
            .ok_or(fs::ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_INTERFACE_ADAPTER_A)?;
        Ok(ObjectWithId(directory, id))
    }

    fn commit(&self) -> Result {
        self.file_system.commit()
    }

    fn free_space_size(&self, path: InStruct<'_, EncodedPath>) -> Result<i64> {
        let path = self.path(&path)?;
        self.file_system.free_space_size(path.as_path())
    }

    fn total_space_size(&self, path: InStruct<'_, EncodedPath>) -> Result<i64> {
        let path = self.path(&path)?;
        self.file_system.total_space_size(path.as_path())
    }

    fn clean_directory_recursively(&self, path: InStruct<'_, EncodedPath>) -> Result {
        let path = self.path(&path)?;
        self.file_system.clean_directory_recursively(path.as_path())
    }

    fn file_time_stamp(&self, path: InStruct<'_, EncodedPath>) -> Result<FileTimeStamp> {
        let path = self.path(&path)?;
        self.file_system.file_time_stamp(path.as_path())
    }

    fn query_entry(
        &self,
        output: OutNonSecureBuffer<'_>,
        input: InNonSecureBuffer<'_>,
        query: QueryId,
        path: InStruct<'_, EncodedPath>,
    ) -> Result {
        match query {
            QueryId::SET_CONCATENATION_FILE_ATTRIBUTE
            | QueryId::IS_SIGNED_SYSTEM_PARTITION_ON_SD_CARD_VALID
            | QueryId::QUERY_UNPREPARED_FILE_INFORMATION => {}
            _ if self.allow_all_operations => {}
            _ => return Err(fs::PERMISSION_DENIED.into()),
        }
        let path = self.path(&path)?;
        with_buffers(output, input, |output, input| {
            self.file_system
                .query_entry(output, input, query, path.as_path())
        })
    }
}
