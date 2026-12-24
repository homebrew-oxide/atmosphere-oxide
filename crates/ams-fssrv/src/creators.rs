// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_fs::{BufferManager, FileSystem, OpenDirectoryMode, Path, Storage, try_arc};
use ams_fssystem::{
    NcaCryptoConfiguration, NcaFileSystemDriver, NcaReader, NcaStorage, SharedStorage,
};
use ams_fssystem_fs::{
    PartitionFileSystem, PartitionFormat, RomFsFileSystem, SubDirectoryFileSystem,
};
use ams_results::{Result, fs};

/// Tables of this size stay in the storage.
const ROM_FS_TABLES_SIZE_MAX: u64 = 128 << 10;

/// Opens a RomFS image, and keeps its tables in memory if they are small.
#[doc(alias = "RomFileSystemCreator")]
pub fn create_rom_file_system(storage: Arc<dyn Storage>) -> Result<Arc<dyn FileSystem>> {
    let is_cached = RomFsFileSystem::required_memory_size(&storage)
        .is_ok_and(|size| (1..ROM_FS_TABLES_SIZE_MAX).contains(&size));
    let file_system = if is_cached {
        match RomFsFileSystem::with_cached_tables(storage.clone()) {
            Err(fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FS_FILE_SYSTEM_A) => {
                RomFsFileSystem::new(storage)?
            }
            result => result?,
        }
    } else {
        RomFsFileSystem::new(storage)?
    };
    Ok(try_arc(
        file_system,
        fs::ALLOCATION_MEMORY_FAILED_IN_ROM_FILE_SYSTEM_CREATOR_A,
    )?)
}

/// Opens a partition image without hashes.
#[doc(alias = "PartitionFileSystemCreator")]
pub fn create_partition_file_system(storage: Arc<dyn Storage>) -> Result<Arc<dyn FileSystem>> {
    Ok(try_arc(
        PartitionFileSystem::new(storage, PartitionFormat::Plain)?,
        fs::ALLOCATION_MEMORY_FAILED_IN_PARTITION_FILE_SYSTEM_CREATOR_A,
    )?)
}

/// Makes a directory the root of a file system. The directory must exist.
#[doc(alias = "SubDirectoryFileSystemCreator")]
pub fn create_sub_directory_file_system(
    base: Arc<dyn FileSystem>,
    path: Path<'_>,
) -> Result<Arc<dyn FileSystem>> {
    base.open_directory(path, OpenDirectoryMode::DIRECTORY)?;
    Ok(try_arc(
        SubDirectoryFileSystem::new(base, path)?,
        fs::ALLOCATION_MEMORY_FAILED_IN_SUB_DIRECTORY_FILE_SYSTEM_CREATOR_A,
    )?)
}

/// Opens content archives with the keys and the buffers of a program.
#[derive(Clone)]
pub struct StorageOnNcaCreator {
    configuration: NcaCryptoConfiguration,
    buffer_manager: Arc<dyn BufferManager>,
}

impl StorageOnNcaCreator {
    pub const fn new(
        configuration: NcaCryptoConfiguration,
        buffer_manager: Arc<dyn BufferManager>,
    ) -> Self {
        Self {
            configuration,
            buffer_manager,
        }
    }

    /// Reads the header of an archive.
    pub fn create_nca_reader(&self, storage: SharedStorage) -> Result<Arc<NcaReader>> {
        try_arc(
            NcaReader::new(storage, &self.configuration)?,
            fs::ALLOCATION_MEMORY_FAILED_IN_STORAGE_ON_NCA_CREATOR_B,
        )
    }

    /// Opens a section of an archive.
    pub fn create(&self, reader: Arc<NcaReader>, fs_index: usize) -> Result<NcaStorage> {
        NcaFileSystemDriver::new(reader, self.buffer_manager.clone()).open_storage(fs_index)
    }

    /// Opens a section of an update. It has the parts of the original that did not change.
    pub fn create_with_patch(
        &self,
        original_reader: Arc<NcaReader>,
        current_reader: Arc<NcaReader>,
        fs_index: usize,
    ) -> Result<NcaStorage> {
        let buffer_manager = self.buffer_manager.clone();
        NcaFileSystemDriver::with_original(original_reader, current_reader, buffer_manager)
            .open_storage(fs_index)
    }
}

impl fmt::Debug for StorageOnNcaCreator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StorageOnNcaCreator")
            .field("configuration", &self.configuration)
            .finish_non_exhaustive()
    }
}
