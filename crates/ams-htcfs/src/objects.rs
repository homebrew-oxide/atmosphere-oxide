// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The objects for the clients of the service.

use ams_fs::{DirectoryEntry, OpenDirectoryMode, OpenMode, ReadOption, WriteOption};
use ams_results::htcfs::{INVALID_ARGUMENT, OUT_OF_HANDLE};
use ams_sf::{
    InNonSecureBuffer, InStruct, Object, ObjectPool, OutArray, OutBuffer, OutNonSecureBuffer,
    Result, ServerManager,
};
use ams_sm::ServiceName;
use ams_tma::{IDeprecatedFileManager, IDirectoryAccessor, IFileAccessor, IFileManager, Path};
use bytemuck::Zeroable;

use crate::client::{Client, OpenDirectory, OpenFile};
use crate::protocol::file_error;

pub const SERVICE_NAME: ServiceName = ServiceName::new("file_io");

/// How many sessions the port of the service has.
pub const MAX_SESSIONS: usize = 30;

/// A server with the limits of the service.
pub type FileServer = ServerManager<1, MAX_SESSIONS, 0x1000, 0x10, 0x100>;

/// How many files, and how many directories, all clients can have open. This is about what fits into
/// the 4 KB that upstream has for each.
const MAX_OBJECTS: usize = 62;

/// The memory for the objects of a [`FileManager`].
#[doc(alias = "FileServiceObjectAllocator")]
#[doc(alias = "DirectoryServiceObjectAllocator")]
#[derive(Debug)]
pub struct FileObjects {
    files: ObjectPool<OpenFile, MAX_OBJECTS>,
    directories: ObjectPool<OpenDirectory, MAX_OBJECTS>,
}

impl FileObjects {
    #[expect(clippy::new_without_default, reason = "this is for a `static`")]
    pub const fn new() -> Self {
        Self {
            files: ObjectPool::new(),
            directories: ObjectPool::new(),
        }
    }
}

/// The object of the service.
///
/// Serve it as [`IFileManager`], or as [`IDeprecatedFileManager`] on systems before 6.0.0.
#[doc(alias = "FileSystemServiceObject")]
#[derive(Debug)]
pub struct FileManager {
    client: &'static Client,
    objects: &'static FileObjects,
}

impl FileManager {
    pub const fn new(client: &'static Client, objects: &'static FileObjects) -> Self {
        Self { client, objects }
    }
}

#[doc(alias = "IsValidPath")]
fn read_path(path: &InStruct<'_, Path>) -> Result<Path> {
    let path = path.read();
    // There has to be a zero at the end.
    match bytemuck::bytes_of(&path).iter().position(|byte| *byte == 0) {
        Some(1..) => Ok(path),
        _ => Err(INVALID_ARGUMENT),
    }
}

#[doc(alias = "ConvertOpenMode")]
fn convert_mode(mode: OpenMode) -> Result<OpenMode> {
    match mode {
        OpenMode::READ => Ok(mode),
        OpenMode::WRITE | OpenMode::READ_WRITE => Ok(mode | OpenMode::ALLOW_APPEND),
        _ => Err(INVALID_ARGUMENT),
    }
}

impl IFileManager for FileManager {
    fn open_file(
        &self,
        path: InStruct<'_, Path>,
        open_mode: OpenMode,
        case_sensitive: bool,
    ) -> Result<Object<dyn IFileAccessor>> {
        let path = read_path(&path)?;
        let mode = convert_mode(open_mode)?;
        let file = self
            .client
            .open_file(path.as_bytes(), mode, case_sensitive)?;
        // This closes the file if there is no room for it.
        let object = self.objects.files.insert(file);
        object.ok_or(file_error(OUT_OF_HANDLE))
    }

    fn file_exists(&self, path: InStruct<'_, Path>, case_sensitive: bool) -> Result<bool> {
        let path = read_path(&path)?;
        self.client.file_exists(path.as_bytes(), case_sensitive)
    }

    fn delete_file(&self, path: InStruct<'_, Path>, case_sensitive: bool) -> Result {
        let path = read_path(&path)?;
        self.client.delete_file(path.as_bytes(), case_sensitive)
    }

    fn rename_file(
        &self,
        old_path: InStruct<'_, Path>,
        new_path: InStruct<'_, Path>,
        case_sensitive: bool,
    ) -> Result {
        let old = read_path(&old_path)?;
        let new = read_path(&new_path)?;
        self.client
            .rename_file(old.as_bytes(), new.as_bytes(), case_sensitive)
    }

    fn get_io_type(&self, path: InStruct<'_, Path>, case_sensitive: bool) -> Result<i32> {
        let path = read_path(&path)?;
        let entry_type = self.client.entry_type(path.as_bytes(), case_sensitive)?;
        Ok(entry_type.0 as i32)
    }

    fn open_directory(
        &self,
        path: InStruct<'_, Path>,
        open_mode: OpenDirectoryMode,
        case_sensitive: bool,
    ) -> Result<Object<dyn IDirectoryAccessor>> {
        let path = read_path(&path)?;
        let directory = self
            .client
            .open_directory(path.as_bytes(), open_mode, case_sensitive)?;
        // This closes the directory if there is no room for it.
        let object = self.objects.directories.insert(directory);
        object.ok_or(file_error(OUT_OF_HANDLE))
    }

    fn directory_exists(&self, path: InStruct<'_, Path>, case_sensitive: bool) -> Result<bool> {
        let path = read_path(&path)?;
        self.client
            .directory_exists(path.as_bytes(), case_sensitive)
    }

    fn create_directory(&self, path: InStruct<'_, Path>, case_sensitive: bool) -> Result {
        let path = read_path(&path)?;
        self.client
            .create_directory(path.as_bytes(), case_sensitive)
    }

    fn delete_directory(
        &self,
        path: InStruct<'_, Path>,
        recursively: bool,
        case_sensitive: bool,
    ) -> Result {
        let path = read_path(&path)?;
        self.client
            .delete_directory(path.as_bytes(), recursively, case_sensitive)
    }

    fn rename_directory(
        &self,
        old_path: InStruct<'_, Path>,
        new_path: InStruct<'_, Path>,
        case_sensitive: bool,
    ) -> Result {
        let old = read_path(&old_path)?;
        let new = read_path(&new_path)?;
        self.client
            .rename_directory(old.as_bytes(), new.as_bytes(), case_sensitive)
    }

    fn create_file(&self, path: InStruct<'_, Path>, size: i64, case_sensitive: bool) -> Result {
        let path = read_path(&path)?;
        self.client
            .create_file(path.as_bytes(), size, case_sensitive)
    }

    fn get_file_time_stamp(
        &self,
        path: InStruct<'_, Path>,
        case_sensitive: bool,
    ) -> Result<(u64, u64, u64)> {
        let path = read_path(&path)?;
        let times = self.client.time_stamps(path.as_bytes(), case_sensitive)?;
        Ok((times.create, times.access, times.modify))
    }

    fn get_case_sensitive_path(&self, path: InStruct<'_, Path>, out: OutBuffer<'_>) -> Result {
        let path = read_path(&path)?;
        self.client.case_sensitive_path(path.as_bytes(), out)
    }

    fn get_disk_free_space(&self, path: InStruct<'_, Path>) -> Result<(i64, i64, i64)> {
        let path = read_path(&path)?;
        let space = self.client.disk_space(path.as_bytes())?;
        Ok((space.free, space.total, space.total_free))
    }
}

/// Old systems never care about the case.
impl IDeprecatedFileManager for FileManager {
    fn open_file(
        &self,
        path: InStruct<'_, Path>,
        open_mode: OpenMode,
    ) -> Result<Object<dyn IFileAccessor>> {
        IFileManager::open_file(self, path, open_mode, false)
    }

    fn file_exists(&self, path: InStruct<'_, Path>) -> Result<bool> {
        IFileManager::file_exists(self, path, false)
    }

    fn delete_file(&self, path: InStruct<'_, Path>) -> Result {
        IFileManager::delete_file(self, path, false)
    }

    fn rename_file(&self, old_path: InStruct<'_, Path>, new_path: InStruct<'_, Path>) -> Result {
        IFileManager::rename_file(self, old_path, new_path, false)
    }

    fn get_io_type(&self, path: InStruct<'_, Path>) -> Result<i32> {
        IFileManager::get_io_type(self, path, false)
    }

    fn open_directory(
        &self,
        path: InStruct<'_, Path>,
        open_mode: OpenDirectoryMode,
    ) -> Result<Object<dyn IDirectoryAccessor>> {
        IFileManager::open_directory(self, path, open_mode, false)
    }

    fn directory_exists(&self, path: InStruct<'_, Path>) -> Result<bool> {
        IFileManager::directory_exists(self, path, false)
    }

    fn create_directory(&self, path: InStruct<'_, Path>) -> Result {
        IFileManager::create_directory(self, path, false)
    }

    fn delete_directory(&self, path: InStruct<'_, Path>, recursively: bool) -> Result {
        IFileManager::delete_directory(self, path, recursively, false)
    }

    fn rename_directory(
        &self,
        old_path: InStruct<'_, Path>,
        new_path: InStruct<'_, Path>,
    ) -> Result {
        IFileManager::rename_directory(self, old_path, new_path, false)
    }

    fn create_file(&self, path: InStruct<'_, Path>, size: i64) -> Result {
        IFileManager::create_file(self, path, size, false)
    }

    fn get_file_time_stamp(&self, path: InStruct<'_, Path>) -> Result<(u64, u64, u64)> {
        IFileManager::get_file_time_stamp(self, path, false)
    }

    fn get_case_sensitive_path(&self, path: InStruct<'_, Path>, out: OutBuffer<'_>) -> Result {
        IFileManager::get_case_sensitive_path(self, path, out)
    }

    fn get_disk_free_space(&self, path: InStruct<'_, Path>) -> Result<(i64, i64, i64)> {
        IFileManager::get_disk_free_space(self, path)
    }
}

impl IFileAccessor for OpenFile {
    fn read_file(
        &self,
        offset: i64,
        mut buffer: OutNonSecureBuffer<'_>,
        _: ReadOption,
    ) -> Result<i64> {
        if offset < 0 {
            return Err(INVALID_ARGUMENT);
        }
        let size = self.read_with(offset, buffer.len(), &mut |at, data| {
            buffer.skip(at).copy_from(data);
        })?;
        Ok(size as i64)
    }

    fn write_file(
        &self,
        offset: i64,
        buffer: InNonSecureBuffer<'_>,
        option: WriteOption,
    ) -> Result {
        if offset < 0 {
            return Err(INVALID_ARGUMENT);
        }
        self.write_with(offset, buffer.len(), option, &mut |at, data| {
            buffer.skip(at).copy_to(data);
        })
    }

    fn get_file_size(&self) -> Result<i64> {
        self.size()
    }

    fn set_file_size(&self, size: i64) -> Result {
        if size < 0 {
            return Err(INVALID_ARGUMENT);
        }
        self.set_size(size)
    }

    fn flush_file(&self) -> Result {
        self.flush()
    }

    fn set_priority_for_file(&self, priority: i32) -> Result {
        self.set_priority(priority)
    }

    fn get_priority_for_file(&self) -> Result<i32> {
        self.priority()
    }
}

impl IDirectoryAccessor for OpenDirectory {
    fn get_entry_count(&self) -> Result<i64> {
        self.entry_count()
    }

    fn read(&self, mut out_entries: OutArray<'_, DirectoryEntry>) -> Result<i64> {
        const SIZE: usize = size_of::<DirectoryEntry>();
        let mut entry = DirectoryEntry::zeroed();
        // The data comes in parts of any size.
        let count = self.read_with(out_entries.len(), &mut |mut at, mut data| {
            while !data.is_empty() {
                let start = at % SIZE;
                let (part, rest) = data.split_at(data.len().min(SIZE - start));
                bytemuck::bytes_of_mut(&mut entry)[start..][..part.len()].copy_from_slice(part);
                if start + part.len() == SIZE {
                    out_entries.set(at / SIZE, &entry);
                }
                at += part.len();
                data = rest;
            }
        })?;
        Ok(count as i64)
    }

    fn set_priority_for_directory(&self, priority: i32) -> Result {
        self.set_priority(priority)
    }

    fn get_priority_for_directory(&self) -> Result<i32> {
        self.priority()
    }
}
