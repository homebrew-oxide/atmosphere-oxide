// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;

use ams_fs::path::is_normalized;
use ams_fs::rom::{
    FindPosition, HierarchicalRomFileTable, MAX_PATH_LENGTH, RomFileInfo, RomFileSystemInformation,
};
use ams_fs::{
    CreateOption, Directory, DirectoryEntry, DirectoryEntryType, File, FileSystem, MemoryStorage,
    OpenDirectoryMode, OpenMode, OperationId, Path, PathFlags, ReadOption, Storage, SubStorage,
    WriteOption, dry_read, dry_set_size, dry_write, try_arc, try_box, try_buffer,
};
use ams_fssystem::buffers::{
    ScopedBufferManagerContext, enable_blocking_allocation, retry_until_allocated,
};
use ams_os::Mutex;
use ams_results::{Error, Result, fs};
use bytemuck::Zeroable;

/// The files and directories of a RomFS image, which cannot be changed.
///
/// All accesses wait until the storage gets the buffers that it needs.
#[derive(Clone)]
pub struct RomFsFileSystem(Arc<Image>);

struct Image {
    storage: Arc<dyn Storage>,
    table: HierarchicalRomFileTable<Arc<dyn Storage>>,
    body_offset: i64,
}

impl RomFsFileSystem {
    /// Reads the tables from the storage whenever they are needed.
    #[doc(alias = "Initialize")]
    pub fn new(storage: Arc<dyn Storage>) -> Result<Self> {
        Self::with_tables(storage, |storage, offset, size| {
            let table = SubStorage::new(storage.clone(), offset, size);
            Ok(try_arc(
                table,
                fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_B,
            )?)
        })
    }

    /// Keeps the tables in memory. [`required_memory_size`](Self::required_memory_size) tells how
    /// large they are.
    #[doc(alias = "Initialize")]
    pub fn with_cached_tables(storage: Arc<dyn Storage>) -> Result<Self> {
        Self::with_tables(storage, |storage, offset, size| {
            let size = usize::try_from(size).map_err(|_| OUT_OF_CACHE)?;
            let mut table = try_buffer(size, OUT_OF_CACHE)?;
            storage.read(offset, &mut table)?;
            Ok(try_arc(
                MemoryStorage::new(table),
                fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_B,
            )?)
        })
    }

    fn with_tables(
        storage: Arc<dyn Storage>,
        open_table: impl Fn(&Arc<dyn Storage>, i64, i64) -> Result<Arc<dyn Storage>>,
    ) -> Result<Self> {
        let _context = ScopedBufferManagerContext::new();
        enable_blocking_allocation();

        let information = read_information(&storage)?;
        let [directory_buckets, directories, file_buckets, files] = information
            .tables()?
            .map(|(offset, size)| open_table(&storage, offset, size));
        let table =
            HierarchicalRomFileTable::new(directory_buckets?, directories?, file_buckets?, files?)?;

        Ok(Self(try_arc(
            Image {
                storage,
                table,
                body_offset: information.body_offset,
            },
            fs::ALLOCATION_MEMORY_FAILED_NEW,
        )?))
    }

    /// Returns how much memory the tables of an image need.
    #[doc(alias = "GetRequiredWorkingMemorySize")]
    pub fn required_memory_size<S: Storage + ?Sized>(storage: &S) -> Result<u64> {
        let information = retry_until_allocated(|| read_information(storage))?;
        // Four numbers without a sign always fit.
        Ok(information
            .tables()?
            .iter()
            .map(|&(_, size)| size.cast_unsigned())
            .fold(0, u64::saturating_add))
    }

    /// Returns where the bytes of a file begin in the image.
    #[doc(alias = "GetFileBaseOffset")]
    pub fn file_base_offset(&self, path: Path<'_>) -> Result<i64> {
        check_format(path)?;
        Ok(self.0.base_offset(&self.file_info(path)?))
    }

    #[doc(alias = "GetFileInfo")]
    fn file_info(&self, path: Path<'_>) -> Result<RomFileInfo> {
        retry_until_allocated(|| self.0.table.open_file(path.as_bytes()).map_err(convert))
    }
}

const OUT_OF_CACHE: Error = fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_A;

impl fmt::Debug for RomFsFileSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RomFsFileSystem")
            .field("body_offset", &self.0.body_offset)
            .finish_non_exhaustive()
    }
}

impl Image {
    /// Offsets of damaged images can wrap around. The storage then refuses the access.
    fn base_offset(&self, info: &RomFileInfo) -> i64 {
        self.body_offset.wrapping_add(info.offset)
    }
}

fn read_information<S: Storage + ?Sized>(storage: &S) -> Result<RomFileSystemInformation> {
    let mut information = RomFileSystemInformation::zeroed();
    storage.read(0, bytemuck::bytes_of_mut(&mut information))?;
    Ok(information)
}

fn check_format(path: Path<'_>) -> Result {
    is_normalized(path.as_bytes(), PathFlags::empty()).map(drop)
}

fn convert(error: Error) -> Error {
    if fs::DBM_NOT_FOUND.contains(error) {
        fs::PATH_NOT_FOUND
    } else {
        error
    }
}

struct RomFsFile {
    image: Arc<Image>,
    offset: i64,
    size: i64,
}

impl File for RomFsFile {
    fn do_read(&self, offset: i64, buffer: &mut [u8], _option: ReadOption) -> Result<usize> {
        let size = dry_read(self, offset, buffer.len(), OpenMode::READ)?;
        let storage_offset = self.offset.wrapping_add(offset);
        retry_until_allocated(|| self.image.storage.read(storage_offset, &mut buffer[..size]))?;
        Ok(size)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], _option: WriteOption) -> Result {
        dry_write(self, offset, buffer.len(), OpenMode::READ)?;
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE)
    }

    fn do_flush(&self) -> Result {
        Ok(())
    }

    fn do_set_size(&self, _size: i64) -> Result {
        dry_set_size(OpenMode::READ)?;
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE)
    }

    fn do_size(&self) -> Result<i64> {
        Ok(self.size)
    }

    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        let storage = &self.image.storage;
        match operation {
            OperationId::INVALIDATE => retry_until_allocated(|| storage.invalidate(0, i64::MAX)),
            OperationId::QUERY_RANGE => {
                if offset < 0 {
                    return Err(fs::INVALID_OFFSET);
                }
                if offset > self.size {
                    return Err(fs::OUT_OF_RANGE);
                }
                let end = offset.wrapping_add(size);
                let size = if end > self.size || end < offset {
                    self.size - offset
                } else {
                    size
                };
                let offset = self.offset.wrapping_add(offset);
                retry_until_allocated(|| {
                    storage.operate_range(output, operation, offset, size, input)
                })
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_ROM_FS_FILE),
        }
    }
}

struct RomFsDirectory {
    image: Arc<Image>,
    first: FindPosition,
    current: Mutex<FindPosition>,
    mode: OpenDirectoryMode,
}

impl RomFsDirectory {
    /// Calls `visit` with up to `max_count` entries from `position` on, and returns their number.
    #[doc(alias = "ReadInternal")]
    fn list(
        &self,
        position: &mut FindPosition,
        max_count: usize,
        mut visit: impl FnMut(usize, DirectoryEntry),
    ) -> Result<usize> {
        let table = &self.image.table;
        let mut buffer = [0; MAX_PATH_LENGTH];
        let mut count = 0;
        if self.mode.contains(OpenDirectoryMode::DIRECTORY) {
            while count < max_count
                && let Some(name) = table.find_next_directory(position, &mut buffer)?
            {
                let entry = DirectoryEntry::new(name, DirectoryEntryType::DIRECTORY, 0);
                visit(count, entry);
                count += 1;
            }
        }
        if self.mode.contains(OpenDirectoryMode::FILE) {
            while count < max_count
                && let Some((name, info)) = table.find_next_file(position, &mut buffer)?
            {
                let entry = DirectoryEntry::new(name, DirectoryEntryType::FILE, info.size);
                visit(count, entry);
                count += 1;
            }
        }
        Ok(count)
    }
}

impl Directory for RomFsDirectory {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        let mut current = self.current.lock();
        retry_until_allocated(|| {
            // Upstream goes on where a failed attempt has stopped and loses the entries before.
            let mut position = *current;
            let count = self.list(&mut position, entries.len(), |index, entry| {
                entries[index] = entry;
            })?;
            *current = position;
            Ok(count)
        })
    }

    fn do_entry_count(&self) -> Result<i64> {
        retry_until_allocated(|| {
            let mut position = self.first;
            Ok(self.list(&mut position, usize::MAX, |_, _| {})? as i64)
        })
    }
}

impl FileSystem for RomFsFileSystem {
    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        check_format(path)?;
        retry_until_allocated(|| match self.0.table.find_open(path.as_bytes()) {
            Ok(_) => Ok(DirectoryEntryType::DIRECTORY),
            Err(error) if error.code() == fs::DBM_INVALID_OPERATION => Ok(DirectoryEntryType::FILE),
            Err(error) => Err(convert(error)),
        })
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        if mode != OpenMode::READ {
            return Err(fs::INVALID_OPEN_MODE);
        }
        check_format(path)?;
        let info = self.file_info(path)?;
        let file = RomFsFile {
            image: self.0.clone(),
            offset: self.0.base_offset(&info),
            size: info.size,
        };
        Ok(try_box(
            file,
            fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_C,
        )?)
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        check_format(path)?;
        let position =
            retry_until_allocated(|| self.0.table.find_open(path.as_bytes()).map_err(convert))?;
        let directory = RomFsDirectory {
            image: self.0.clone(),
            first: position,
            current: Mutex::new(position),
            mode,
        };
        Ok(try_box(
            directory,
            fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_D,
        )?)
    }

    fn do_commit(&self) -> Result {
        Ok(())
    }

    fn do_free_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Ok(0)
    }

    fn do_create_file(&self, _path: Path<'_>, _size: i64, _option: CreateOption) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_delete_file(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_create_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_delete_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_delete_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_rename_file(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_rename_directory(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_clean_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_commit_provisionally(&self, _counter: i64) -> Result {
        Err(fs::UNSUPPORTED_COMMIT_PROVISIONALLY_FOR_ROM_FS_FILE_SYSTEM)
    }
}
