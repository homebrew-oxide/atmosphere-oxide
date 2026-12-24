// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The files of a RomFS image.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_os::Mutex;
use ams_results::{Error, Result, fs};
use bytemuck::Zeroable;

use crate::path::ENTRY_NAME_LENGTH_MAX;
use crate::rom::{
    FindPosition, HierarchicalRomFileTable, MAX_PATH_LENGTH, RomFileInfo, RomFileSystemInformation,
};
use crate::{
    CreateOption, Directory, DirectoryEntry, DirectoryEntryType, File, FileSystem, MemoryStorage,
    OpenDirectoryMode, OpenMode, OperationId, Path, ReadOption, Storage, SubStorage, WriteOption,
    dry_read, try_arc, try_box,
};

/// Turns the errors of the storage below into those for RomFS images, so that programs can tell
/// damaged own data from other damaged data.
#[doc(alias("ConvertRomFsResult", "ConvertNcaCorruptedResult"))]
fn convert(error: Error) -> Error {
    match error.code() {
        fs::UNSUPPORTED_VERSION => fs::UNSUPPORTED_ROM_VERSION,

        fs::INVALID_NCA_FILE_SYSTEM_TYPE => fs::INVALID_ROM_NCA_FILE_SYSTEM_TYPE,
        fs::INVALID_ACID_FILE_SIZE => fs::INVALID_ROM_ACID_FILE_SIZE,
        fs::INVALID_ACID_SIZE => fs::INVALID_ROM_ACID_SIZE,
        fs::INVALID_ACID => fs::INVALID_ROM_ACID,
        fs::ACID_VERIFICATION_FAILED => fs::ROM_ACID_VERIFICATION_FAILED,
        fs::INVALID_NCA_SIGNATURE => fs::INVALID_ROM_NCA_SIGNATURE,
        fs::NCA_HEADER_SIGNATURE1_VERIFICATION_FAILED => {
            fs::ROM_NCA_HEADER_SIGNATURE1_VERIFICATION_FAILED
        }
        fs::NCA_HEADER_SIGNATURE2_VERIFICATION_FAILED => {
            fs::ROM_NCA_HEADER_SIGNATURE2_VERIFICATION_FAILED
        }
        fs::NCA_FS_HEADER_HASH_VERIFICATION_FAILED => {
            fs::ROM_NCA_FS_HEADER_HASH_VERIFICATION_FAILED
        }
        fs::INVALID_NCA_KEY_INDEX => fs::INVALID_ROM_NCA_KEY_INDEX,
        fs::INVALID_NCA_FS_HEADER_HASH_TYPE => fs::INVALID_ROM_NCA_FS_HEADER_HASH_TYPE,
        fs::INVALID_NCA_FS_HEADER_ENCRYPTION_TYPE => fs::INVALID_ROM_NCA_FS_HEADER_ENCRYPTION_TYPE,
        fs::INVALID_HIERARCHICAL_SHA256_BLOCK_SIZE => {
            fs::INVALID_ROM_HIERARCHICAL_SHA256_BLOCK_SIZE
        }
        fs::INVALID_HIERARCHICAL_SHA256_LAYER_COUNT => {
            fs::INVALID_ROM_HIERARCHICAL_SHA256_LAYER_COUNT
        }
        fs::HIERARCHICAL_SHA256_BASE_STORAGE_TOO_LARGE => {
            fs::ROM_HIERARCHICAL_SHA256_BASE_STORAGE_TOO_LARGE
        }
        fs::HIERARCHICAL_SHA256_HASH_VERIFICATION_FAILED => {
            fs::ROM_HIERARCHICAL_SHA256_HASH_VERIFICATION_FAILED
        }
        error if fs::NCA_CORRUPTED.contains(error) => fs::NCA_CORRUPTED.into(),

        fs::INCORRECT_INTEGRITY_VERIFICATION_MAGIC => {
            fs::INCORRECT_ROM_INTEGRITY_VERIFICATION_MAGIC
        }
        fs::INVALID_ZERO_HASH => fs::INVALID_ROM_ZERO_HASH,
        fs::NON_REAL_DATA_VERIFICATION_FAILED => fs::ROM_NON_REAL_DATA_VERIFICATION_FAILED,
        fs::INVALID_HIERARCHICAL_INTEGRITY_VERIFICATION_LAYER_COUNT => {
            fs::INVALID_ROM_HIERARCHICAL_INTEGRITY_VERIFICATION_LAYER_COUNT
        }
        fs::CLEARED_REAL_DATA_VERIFICATION_FAILED => fs::CLEARED_ROM_REAL_DATA_VERIFICATION_FAILED,
        fs::UNCLEARED_REAL_DATA_VERIFICATION_FAILED => {
            fs::UNCLEARED_ROM_REAL_DATA_VERIFICATION_FAILED
        }
        error if fs::INTEGRITY_VERIFICATION_STORAGE_CORRUPTED.contains(error) => {
            fs::INTEGRITY_VERIFICATION_STORAGE_CORRUPTED.into()
        }

        fs::GPT_HEADER_VERIFICATION_FAILED => fs::ROM_GPT_HEADER_VERIFICATION_FAILED,
        error if fs::BUILT_IN_STORAGE_CORRUPTED.contains(error) => {
            fs::BUILT_IN_STORAGE_CORRUPTED.into()
        }

        fs::INVALID_SHA256_PARTITION_HASH_TARGET => fs::INVALID_ROM_SHA256_PARTITION_HASH_TARGET,
        fs::SHA256_PARTITION_HASH_VERIFICATION_FAILED => {
            fs::ROM_SHA256_PARTITION_HASH_VERIFICATION_FAILED
        }
        fs::PARTITION_SIGNATURE_VERIFICATION_FAILED => {
            fs::ROM_PARTITION_SIGNATURE_VERIFICATION_FAILED
        }
        fs::SHA256_PARTITION_SIGNATURE_VERIFICATION_FAILED => {
            fs::ROM_SHA256_PARTITION_SIGNATURE_VERIFICATION_FAILED
        }
        fs::INVALID_PARTITION_ENTRY_OFFSET => fs::INVALID_ROM_PARTITION_ENTRY_OFFSET,
        fs::INVALID_SHA256_PARTITION_META_DATA_SIZE => {
            fs::INVALID_ROM_SHA256_PARTITION_META_DATA_SIZE
        }
        error if fs::PARTITION_FILE_SYSTEM_CORRUPTED.contains(error) => {
            fs::PARTITION_FILE_SYSTEM_CORRUPTED.into()
        }

        fs::HOST_ENTRY_CORRUPTED => fs::ROM_HOST_ENTRY_CORRUPTED,
        fs::HOST_FILE_DATA_CORRUPTED => fs::ROM_HOST_FILE_DATA_CORRUPTED,
        fs::HOST_FILE_CORRUPTED => fs::ROM_HOST_FILE_CORRUPTED,
        fs::INVALID_HOST_HANDLE => fs::INVALID_ROM_HOST_HANDLE,
        error if fs::HOST_FILE_SYSTEM_CORRUPTED.contains(error) => {
            fs::HOST_FILE_SYSTEM_CORRUPTED.into()
        }

        fs::INVALID_ALLOCATION_TABLE_BLOCK => fs::INVALID_ROM_ALLOCATION_TABLE_BLOCK,
        fs::INVALID_KEY_VALUE_LIST_ELEMENT_INDEX => fs::INVALID_ROM_KEY_VALUE_LIST_ELEMENT_INDEX,
        error if fs::DATABASE_CORRUPTED.contains(error) => fs::DATABASE_CORRUPTED.into(),

        error if fs::NOT_FOUND.contains(error) => fs::PATH_NOT_FOUND,
        error if fs::PERMISSION_DENIED.contains(error) => fs::TARGET_LOCKED,
        fs::INCOMPATIBLE_PATH => fs::PATH_NOT_FOUND,
        _ => error,
    }
}

#[doc(alias = "ReadFile")]
fn read(image: &dyn Storage, offset: i64, buffer: &mut [u8]) -> Result {
    if buffer.is_empty() {
        return Ok(());
    }
    image.read(offset, buffer).map_err(convert)
}

#[doc(alias = "ReadFileHeader")]
fn read_information(image: &dyn Storage) -> Result<RomFileSystemInformation> {
    let mut information = RomFileSystemInformation::zeroed();
    read(image, 0, bytemuck::bytes_of_mut(&mut information))?;
    Ok(information)
}

/// Returns the size of all tables together, or an error if the image is damaged.
#[doc(alias = "CalculateRequiredWorkingMemorySize")]
fn table_size(information: &RomFileSystemInformation) -> Result<usize> {
    let sizes = [
        information.directory_bucket_size,
        information.directory_entry_size,
        information.file_bucket_size,
        information.file_entry_size,
    ];
    sizes
        .into_iter()
        .try_fold(0_usize, |sum, size| {
            sum.checked_add(usize::try_from(size).ok()?)
        })
        .and_then(|sum| sum.checked_next_multiple_of(8))
        .ok_or(fs::INVALID_SIZE)
}

struct RomFsImage {
    storage: Arc<dyn Storage>,
    table: HierarchicalRomFileTable<SubStorage<Arc<dyn Storage>>>,
    body_offset: i64,
}

impl RomFsImage {
    /// Returns where the bytes of a file start in the image.
    fn start_of(&self, info: RomFileInfo) -> Result<i64> {
        let start = self.body_offset.checked_add(info.offset);
        start
            .filter(|&start| start >= 0 && info.size >= 0 && start.checked_add(info.size).is_some())
            .ok_or(fs::ROM_CORRUPTED.into())
    }

    fn file_info(&self, path: Path<'_>) -> Result<RomFileInfo> {
        self.table.open_file(path.as_bytes()).map_err(not_found)
    }
}

/// The table has its own errors for paths that lead to nothing or to something else.
fn not_found(error: Error) -> Error {
    match error == fs::DBM_INVALID_OPERATION || fs::DBM_NOT_FOUND.contains(error) {
        true => fs::PATH_NOT_FOUND,
        false => error,
    }
}

/// The files of a RomFS image, which nobody can change.
///
/// Errors about damaged data below the image become those for damaged RomFS images.
pub struct RomFsFileSystem {
    image: Arc<RomFsImage>,
}

impl RomFsFileSystem {
    /// Reads the tables of the image every time.
    pub fn new(image: Arc<dyn Storage>) -> Result<Self> {
        let information = read_information(&*image)?;
        Self::with_tables(image.clone(), image, &information)
    }

    /// Keeps the tables of the image in `cache`, which needs [`cache_size`](Self::cache_size)
    /// bytes.
    pub fn with_cache(image: Arc<dyn Storage>, mut cache: Vec<u8>) -> Result<Self> {
        let mut information = read_information(&*image)?;
        if cache.len() < table_size(&information)? {
            return Err(fs::PRECONDITION_VIOLATION.into());
        }

        let RomFileSystemInformation {
            directory_bucket_offset,
            directory_bucket_size,
            directory_entry_offset,
            directory_entry_size,
            file_bucket_offset,
            file_bucket_size,
            file_entry_offset,
            file_entry_size,
            ..
        } = &mut information;
        let mut start = 0;
        for (offset, size) in [
            (directory_bucket_offset, directory_bucket_size),
            (directory_entry_offset, directory_entry_size),
            (file_bucket_offset, file_bucket_size),
            (file_entry_offset, file_entry_size),
        ] {
            let end = start + *size as usize;
            read(&*image, *offset, &mut cache[start..end])?;
            *offset = start as i64;
            start = end;
        }

        let error = fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_A;
        let tables = try_arc(MemoryStorage::new(cache), error)?;
        Self::with_tables(image, tables, &information)
    }

    /// Returns how much memory [`with_cache`](Self::with_cache) needs for an image.
    ///
    /// The number comes from the image, so a damaged one can ask for more than there is.
    /// [`try_buffer`](crate::try_buffer) returns an error then.
    #[doc(alias = "GetRequiredWorkingMemorySize")]
    pub fn cache_size(image: &dyn Storage) -> Result<usize> {
        table_size(&read_information(image)?)
    }

    fn with_tables(
        storage: Arc<dyn Storage>,
        tables: Arc<dyn Storage>,
        information: &RomFileSystemInformation,
    ) -> Result<Self> {
        let image = RomFsImage {
            storage,
            table: HierarchicalRomFileTable::from_image(tables, information)?,
            body_offset: information.body_offset,
        };
        let image = try_arc(image, fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_A)?;
        Ok(Self { image })
    }

    /// Returns where the bytes of a file start in the image.
    #[doc(alias = "GetFileBaseOffset")]
    pub fn file_base_offset(&self, path: Path<'_>) -> Result<i64> {
        self.image.start_of(self.image.file_info(path)?)
    }
}

impl fmt::Debug for RomFsFileSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RomFsFileSystem").finish_non_exhaustive()
    }
}

impl FileSystem for RomFsFileSystem {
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

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        match self.image.table.find_open(path.as_bytes()) {
            Ok(_) => Ok(DirectoryEntryType::DIRECTORY),
            Err(fs::DBM_INVALID_OPERATION) => Ok(DirectoryEntryType::FILE),
            Err(error) => Err(not_found(error)),
        }
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        if mode != OpenMode::READ {
            return Err(fs::INVALID_OPEN_MODE);
        }
        let info = self.image.file_info(path)?;
        let file = RomFsFile {
            start: self.image.start_of(info)?,
            size: info.size,
            image: self.image.clone(),
        };
        let error = fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_B;
        Ok(try_box(file, error)?)
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        let first = self.image.table.find_open(path.as_bytes());
        let first = first.map_err(not_found)?;
        let directory = RomFsDirectory {
            image: self.image.clone(),
            first,
            next: Mutex::new(first),
            mode,
        };
        let error = fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_C;
        Ok(try_box(directory, error)?)
    }

    fn do_commit(&self) -> Result {
        Ok(())
    }

    fn do_free_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Ok(0)
    }

    fn do_total_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Err(fs::UNSUPPORTED_GET_TOTAL_SPACE_SIZE_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_clean_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_commit_provisionally(&self, _counter: i64) -> Result {
        Err(fs::UNSUPPORTED_COMMIT_PROVISIONALLY_FOR_ROM_FS_FILE_SYSTEM)
    }

    fn do_rollback(&self) -> Result {
        Ok(())
    }
}

struct RomFsFile {
    image: Arc<RomFsImage>,
    start: i64,
    size: i64,
}

impl File for RomFsFile {
    fn do_read(&self, offset: i64, buffer: &mut [u8], _option: ReadOption) -> Result<usize> {
        let count = dry_read(self, offset, buffer.len(), OpenMode::READ)?;
        // Upstream reads as much as the buffer has, also after the end of the file.
        let buffer = &mut buffer[..count];
        read(&*self.image.storage, self.start + offset, buffer)?;
        Ok(count)
    }

    fn do_write(&self, _offset: i64, _buffer: &[u8], _option: WriteOption) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE)
    }

    fn do_flush(&self) -> Result {
        Ok(())
    }

    fn do_set_size(&self, _size: i64) -> Result {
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
            OperationId::INVALIDATE => storage.invalidate(0, i64::MAX),
            OperationId::QUERY_RANGE => {
                if offset < 0 {
                    return Err(fs::INVALID_OFFSET);
                }
                if offset > self.size {
                    return Err(fs::OUT_OF_RANGE);
                }
                let rest = self.size - offset;
                let size = match (0..=rest).contains(&size) {
                    true => size,
                    false => rest,
                };
                storage.operate_range(output, operation, self.start + offset, size, input)
            }
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_ROM_FS_FILE),
        }
    }
}

struct RomFsDirectory {
    image: Arc<RomFsImage>,
    first: FindPosition,
    next: Mutex<FindPosition>,
    mode: OpenDirectoryMode,
}

const _: () = assert!(
    MAX_PATH_LENGTH <= ENTRY_NAME_LENGTH_MAX,
    "an entry has room for all names"
);

impl RomFsDirectory {
    /// Calls `use_entry` with the name, type and size of the next entry. Directories come first.
    #[doc(alias = "ReadInternal")]
    fn next(
        &self,
        position: &mut FindPosition,
        name: &mut [u8; MAX_PATH_LENGTH],
        use_entry: impl FnOnce(&[u8], DirectoryEntryType, i64),
    ) -> Result<bool> {
        let table = &self.image.table;
        if self.mode.contains(OpenDirectoryMode::DIRECTORY)
            && let Some(name) = table.find_next_directory(position, name)?
        {
            use_entry(name, DirectoryEntryType::DIRECTORY, 0);
            return Ok(true);
        }
        if self.mode.contains(OpenDirectoryMode::FILE)
            && let Some((name, info)) = table.find_next_file(position, name)?
        {
            use_entry(name, DirectoryEntryType::FILE, info.size);
            return Ok(true);
        }
        Ok(false)
    }
}

fn name_buffer() -> Result<Box<[u8; MAX_PATH_LENGTH]>> {
    let error = fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_E;
    try_box([0; MAX_PATH_LENGTH], error)
}

impl Directory for RomFsDirectory {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        let mut name = name_buffer()?;
        let mut position = self.next.lock();
        for (index, entry) in entries.iter_mut().enumerate() {
            let has_entry = self.next(&mut position, &mut name, |name, entry_type, size| {
                *entry = DirectoryEntry::new(name, entry_type, size);
            })?;
            if !has_entry {
                return Ok(index);
            }
        }
        Ok(entries.len())
    }

    fn do_entry_count(&self) -> Result<i64> {
        let mut name = name_buffer()?;
        let mut position = self.first;
        let mut count = 0;
        while self.next(&mut position, &mut name, |_, _, _| ())? {
            count += 1;
        }
        Ok(count)
    }
}
