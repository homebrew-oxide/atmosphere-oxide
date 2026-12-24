// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod meta;

use alloc::boxed::Box;
use alloc::sync::Arc;

use ams_crypto::Digest;
use ams_fs::{
    CreateOption, Directory, DirectoryEntry, DirectoryEntryType, File, FileSystem,
    OpenDirectoryMode, OpenMode, OperationId, Path, ReadOption, Storage, WriteOption, dry_read,
    dry_set_size, dry_write, try_arc, try_box,
};
use ams_os::Mutex;
use ams_results::{Result, fs};

pub use meta::{HashTarget, PartitionEntry, PartitionFileSystemMeta, PartitionFormat};

#[cfg(all(target_feature = "aes", target_feature = "sha2"))]
type Sha256 = ams_crypto_arm64::Sha256;
#[cfg(not(all(target_feature = "aes", target_feature = "sha2")))]
type Sha256 = ams_crypto::Sha256;

/// The files of a partition image. There are no directories in it.
///
/// Files can be written if the storage allows that, but neither their size nor their names can
/// change.
#[doc(alias("PartitionFileSystemCore", "Sha256PartitionFileSystem"))]
#[derive(Clone)]
pub struct PartitionFileSystem(Arc<Image>);

struct Image {
    storage: Arc<dyn Storage>,
    meta: PartitionFileSystemMeta,
}

impl PartitionFileSystem {
    #[doc(alias = "Initialize")]
    pub fn new(storage: Arc<dyn Storage>, format: PartitionFormat) -> Result<Self> {
        let meta = PartitionFileSystemMeta::read(&storage, format)?;
        Self::with_meta(storage, meta)
    }

    /// Uses metadata that was read before, for example with a check of its hash.
    #[doc(alias = "Initialize")]
    pub fn with_meta(storage: Arc<dyn Storage>, meta: PartitionFileSystemMeta) -> Result<Self> {
        Ok(Self(try_arc(
            Image { storage, meta },
            fs::ALLOCATION_MEMORY_FAILED_IN_PARTITION_FILE_SYSTEM_A,
        )?))
    }

    pub fn meta(&self) -> &PartitionFileSystemMeta {
        &self.0.meta
    }

    /// Returns where the bytes of a file begin in the image.
    #[doc(alias = "GetFileBaseOffset")]
    pub fn file_base_offset(&self, path: Path<'_>) -> Result<i64> {
        Ok(self.0.base_offset(&self.entry(path)?))
    }

    fn entry(&self, path: Path<'_>) -> Result<PartitionEntry> {
        let name = path.as_bytes().get(1..).unwrap_or_default();
        self.meta()
            .entry_index(name)
            .and_then(|index| self.meta().entry(index))
            .ok_or(fs::PATH_NOT_FOUND)
    }
}

impl core::fmt::Debug for PartitionFileSystem {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PartitionFileSystem")
            .field("entry_count", &self.meta().entry_count())
            .finish_non_exhaustive()
    }
}

impl Image {
    /// Offsets of damaged images can wrap around. The storage then refuses the access.
    fn base_offset(&self, entry: &PartitionEntry) -> i64 {
        (self.meta.size() as u64)
            .wrapping_add(entry.offset)
            .cast_signed()
    }
}

struct PartitionFile {
    image: Arc<Image>,
    entry: PartitionEntry,
    mode: OpenMode,
}

impl PartitionFile {
    fn size(&self) -> i64 {
        self.entry.size.cast_signed()
    }

    fn storage_offset(&self, offset: i64) -> i64 {
        self.image.base_offset(&self.entry).wrapping_add(offset)
    }

    /// Reads a range that includes a part of what has a hash, and checks that.
    fn read_hashed(&self, offset: i64, buffer: &mut [u8], target: &HashTarget) -> Result {
        // Only a hash of the start of a file is supported.
        if target.offset != 0 || u64::from(target.size) > self.entry.size {
            return Err(fs::INVALID_SHA256_PARTITION_HASH_TARGET);
        }
        let storage_offset = self.storage_offset(offset);
        if storage_offset < offset {
            return Err(fs::OUT_OF_RANGE);
        }

        let hash_size = i64::from(target.size);
        let end = offset + buffer.len() as i64;
        let mut hasher = Sha256::new();
        if offset == 0 && hash_size <= end {
            self.image.storage.read(storage_offset, buffer)?;
            hasher.update(&buffer[..target.size as usize]);
        } else if end <= hash_size {
            // All bytes have to be read to check the hash, but only some of them are wanted.
            let mut chunk = [0; 0x200];
            let mut chunk_offset = 0;
            while chunk_offset < hash_size {
                let size = (hash_size - chunk_offset).min(chunk.len() as i64);
                let chunk = &mut chunk[..size as usize];
                self.image
                    .storage
                    .read(self.storage_offset(chunk_offset), chunk)?;
                hasher.update(chunk);

                let start = offset.max(chunk_offset);
                let end = end.min(chunk_offset + size);
                if start < end {
                    let wanted =
                        &chunk[(start - chunk_offset) as usize..(end - chunk_offset) as usize];
                    buffer[(start - offset) as usize..][..wanted.len()].copy_from_slice(wanted);
                }
                chunk_offset += size;
            }
        } else {
            return Err(fs::INVALID_SHA256_PARTITION_HASH_TARGET);
        }

        if hasher.finish() != target.hash {
            buffer.fill(0);
            return Err(fs::SHA256_PARTITION_HASH_VERIFICATION_FAILED);
        }
        Ok(())
    }
}

impl File for PartitionFile {
    fn do_read(&self, offset: i64, buffer: &mut [u8], _option: ReadOption) -> Result<usize> {
        let size = dry_read(self, offset, buffer.len(), self.mode)?;
        let buffer = &mut buffer[..size];
        match &self.entry.hash_target {
            Some(target) if target.overlaps(offset, size) => {
                self.read_hashed(offset, buffer, target)?;
            }
            _ => self
                .image
                .storage
                .read(self.storage_offset(offset), buffer)?,
        }
        Ok(size)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], _option: WriteOption) -> Result {
        if dry_write(self, offset, buffer.len(), self.mode)? {
            return Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE);
        }
        self.image
            .storage
            .write(self.storage_offset(offset), buffer)
    }

    fn do_flush(&self) -> Result {
        if !self.mode.contains(OpenMode::WRITE) {
            return Ok(());
        }
        self.image.storage.flush()
    }

    fn do_set_size(&self, _size: i64) -> Result {
        dry_set_size(self.mode)?;
        Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE)
    }

    fn do_size(&self) -> Result<i64> {
        Ok(self.size())
    }

    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        let (offset, size) = match operation {
            OperationId::INVALIDATE => {
                if !self.mode.contains(OpenMode::READ) {
                    return Err(fs::READ_NOT_PERMITTED);
                }
                if self.mode.contains(OpenMode::WRITE) {
                    return Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_PARTITION_FILE);
                }
                (0, i64::MAX)
            }
            OperationId::QUERY_RANGE => {
                if !(0..=self.size()).contains(&offset) {
                    return Err(fs::OUT_OF_RANGE);
                }
                let end = offset.wrapping_add(size);
                if end > self.size() || end < offset {
                    return Err(fs::INVALID_SIZE);
                }
                (self.storage_offset(offset), size)
            }
            _ => return Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_PARTITION_FILE),
        };
        self.image
            .storage
            .operate_range(output, operation, offset, size, input)
    }
}

impl HashTarget {
    fn overlaps(&self, offset: i64, size: usize) -> bool {
        let start = self.offset.cast_signed();
        let end = start.wrapping_add(i64::from(self.size));
        start < offset + size as i64 && offset < end
    }
}

struct PartitionDirectory {
    image: Arc<Image>,
    next_index: Mutex<usize>,
    mode: OpenDirectoryMode,
}

impl PartitionDirectory {
    /// All entries are files.
    fn entry_count(&self) -> usize {
        if self.mode.contains(OpenDirectoryMode::FILE) {
            self.image.meta.entry_count()
        } else {
            0
        }
    }
}

impl Directory for PartitionDirectory {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        let meta = &self.image.meta;
        let mut next_index = self.next_index.lock();
        let indices = *next_index..self.entry_count();
        let count = entries.len().min(indices.len());
        for (entry, index) in entries.iter_mut().zip(indices) {
            let size = meta.entry(index).map(|entry| entry.size.cast_signed());
            // Upstream reads whatever is behind the names. The other files must stay visible.
            let name = meta.entry_name(index).unwrap_or_default();
            *entry = DirectoryEntry::new(name, DirectoryEntryType::FILE, size.unwrap_or_default());
        }
        *next_index += count;
        Ok(count)
    }

    fn do_entry_count(&self) -> Result<i64> {
        Ok(self.entry_count() as i64)
    }
}

impl FileSystem for PartitionFileSystem {
    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        if !path.starts_with(b"/") {
            return Err(fs::INVALID_PATH_FORMAT);
        }
        if path == Path::ROOT {
            return Ok(DirectoryEntryType::DIRECTORY);
        }
        self.entry(path)?;
        Ok(DirectoryEntryType::FILE)
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        let file = PartitionFile {
            image: self.0.clone(),
            entry: self.entry(path)?,
            mode,
        };
        Ok(try_box(
            file,
            fs::ALLOCATION_MEMORY_FAILED_IN_PARTITION_FILE_SYSTEM_B,
        )?)
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        if path != Path::ROOT {
            return Err(fs::PATH_NOT_FOUND);
        }
        let directory = PartitionDirectory {
            image: self.0.clone(),
            next_index: Mutex::new(0),
            mode,
        };
        Ok(try_box(
            directory,
            fs::ALLOCATION_MEMORY_FAILED_IN_PARTITION_FILE_SYSTEM_C,
        )?)
    }

    fn do_commit(&self) -> Result {
        Ok(())
    }

    fn do_create_file(&self, _path: Path<'_>, _size: i64, _option: CreateOption) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE_SYSTEM)
    }

    fn do_delete_file(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE_SYSTEM)
    }

    fn do_create_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE_SYSTEM)
    }

    fn do_delete_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE_SYSTEM)
    }

    fn do_delete_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE_SYSTEM)
    }

    fn do_rename_file(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE_SYSTEM)
    }

    fn do_rename_directory(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE_SYSTEM)
    }

    fn do_clean_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE_SYSTEM)
    }

    fn do_commit_provisionally(&self, _counter: i64) -> Result {
        Err(fs::UNSUPPORTED_COMMIT_PROVISIONALLY_FOR_PARTITION_FILE_SYSTEM)
    }
}
