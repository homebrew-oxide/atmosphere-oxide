// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Error, Result, fs};
use bytemuck::{Pod, Zeroable};

use super::key_value_storage::{DAMAGED, EntryKey, INVALID_POSITION, KeyValueStorage};
use super::path_tool::{EntryName, MAX_PATH_LENGTH, PathParser};
use super::{RomFileInfo, RomFileSystemInformation};
use crate::{Storage, SubStorage, check_offset_and_size};

/// The position of the root directory.
const ROOT_POSITION: u32 = 0;

/// Identifies a directory of a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct RomDirectoryId(pub u32);

/// Identifies a file of a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct RomFileId(pub u32);

#[doc(alias = "RomDirectoryEntry")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct DirectoryEntry {
    /// The next directory with the same parent.
    next: u32,
    /// The first directory in this one.
    directory: u32,
    /// The first file in this one.
    file: u32,
}

#[doc(alias = "RomFileEntry")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C, packed(4))]
struct FileEntry {
    /// The next file with the same parent.
    next: u32,
    offset: i64,
    size: i64,
}

impl FileEntry {
    fn info(&self) -> RomFileInfo {
        RomFileInfo {
            offset: self.offset,
            size: self.size,
        }
    }
}

/// How far the entries of a directory have been listed.
///
/// See [`HierarchicalRomFileTable::find_open`].
#[derive(Clone, Copy, Debug)]
pub struct FindPosition {
    next_directory: u32,
    next_file: u32,
    /// How many entries there can still be. A list that goes on after that is a circle.
    directories_left: i64,
    files_left: i64,
}

/// The directories and files of a RomFS image.
///
/// There are two hash tables, one for directories and one for files. An entry is found by the
/// position of its parent and its name. The entries of a directory are also lists, in the order in
/// which they were created.
///
/// ```
/// use ams_fs::MemoryStorage;
/// use ams_fs::rom::{HierarchicalRomFileTable, RomFileInfo};
///
/// let storages = [0x10, 0x100, 0x10, 0x100].map(|size| MemoryStorage::new(vec![0; size]));
/// let [directory_buckets, directories, file_buckets, files] = &storages;
/// HierarchicalRomFileTable::format(&directory_buckets, &file_buckets)?;
///
/// let mut table =
///     HierarchicalRomFileTable::new(directory_buckets, directories, file_buckets, files)?;
/// table.create_root_directory()?;
/// table.create_directory(b"/font")?;
/// let info = RomFileInfo { offset: 0, size: 0x40 };
/// table.create_file(b"/font/latin", info)?;
///
/// assert_eq!(table.open_file(b"/font/latin")?, info);
/// # Ok::<(), ams_results::Error>(())
/// ```
#[derive(Debug)]
pub struct HierarchicalRomFileTable<S> {
    directories: KeyValueStorage<S, DirectoryEntry>,
    files: KeyValueStorage<S, FileEntry>,
}

impl<S: Storage> HierarchicalRomFileTable<S> {
    /// The size of the buckets for `count` directories.
    #[doc(alias = "QueryDirectoryEntryBucketStorageSize")]
    pub const fn directory_bucket_storage_size(count: u32) -> i64 {
        KeyValueStorage::<S, DirectoryEntry>::bucket_storage_size(count)
    }

    /// The size of a directory with a name of `name_size` bytes.
    #[doc(alias = "QueryDirectoryEntrySize")]
    pub const fn directory_entry_size(name_size: u32) -> i64 {
        KeyValueStorage::<S, DirectoryEntry>::entry_size(name_size)
    }

    /// The size of the buckets for `count` files.
    #[doc(alias = "QueryFileEntryBucketStorageSize")]
    pub const fn file_bucket_storage_size(count: u32) -> i64 {
        KeyValueStorage::<S, FileEntry>::bucket_storage_size(count)
    }

    /// The size of a file with a name of `name_size` bytes.
    #[doc(alias = "QueryFileEntrySize")]
    pub const fn file_entry_size(name_size: u32) -> i64 {
        KeyValueStorage::<S, FileEntry>::entry_size(name_size)
    }

    /// Makes the buckets of a new table.
    pub fn format(directory_buckets: &S, file_buckets: &S) -> Result {
        KeyValueStorage::<S, DirectoryEntry>::format(directory_buckets)?;
        KeyValueStorage::<S, FileEntry>::format(file_buckets)
    }

    pub fn new(directory_buckets: S, directories: S, file_buckets: S, files: S) -> Result<Self> {
        Ok(Self {
            directories: KeyValueStorage::new(directory_buckets, directories)?,
            files: KeyValueStorage::new(file_buckets, files)?,
        })
    }

    /// Adds the root directory to a new table, which has to be the first entry.
    pub fn create_root_directory(&mut self) -> Result {
        let key = EntryKey {
            parent: ROOT_POSITION,
            name: EntryName::ROOT,
        };
        self.directories.add(key, Self::EMPTY_DIRECTORY)?;
        Ok(())
    }

    const EMPTY_DIRECTORY: DirectoryEntry = DirectoryEntry {
        next: INVALID_POSITION,
        directory: INVALID_POSITION,
        file: INVALID_POSITION,
    };

    pub fn create_directory(&mut self, path: &[u8]) -> Result<RomDirectoryId> {
        let (key, mut parent) = self.find_directory(path)?;
        self.check_does_not_exist(key)?;

        let new = self
            .directories
            .add(key, Self::EMPTY_DIRECTORY)
            .map_err(|error| convert(error, fs::DBM_KEY_FULL, fs::DBM_DIRECTORY_ENTRY_FULL))?;

        if parent.directory == INVALID_POSITION {
            parent.directory = new;
            self.directories.set_by_position(key.parent, parent)?;
        } else {
            self.directories
                .append(parent.directory, new, |entry| &mut entry.next)?;
        }
        Ok(RomDirectoryId(new))
    }

    pub fn create_file(&mut self, path: &[u8], info: RomFileInfo) -> Result<RomFileId> {
        let (key, mut parent) = self.find_file(path)?;
        self.check_does_not_exist(key)?;

        let entry = FileEntry {
            next: INVALID_POSITION,
            offset: info.offset,
            size: info.size,
        };
        let new = self
            .files
            .add(key, entry)
            .map_err(|error| convert(error, fs::DBM_KEY_FULL, fs::DBM_FILE_ENTRY_FULL))?;

        if parent.file == INVALID_POSITION {
            parent.file = new;
            self.directories.set_by_position(key.parent, parent)?;
        } else {
            self.files
                .append(parent.file, new, |entry| &mut entry.next)?;
        }
        Ok(RomFileId(new))
    }

    #[doc(alias = "ConvertPathToDirectoryId")]
    pub fn directory_id(&self, path: &[u8]) -> Result<RomDirectoryId> {
        let (key, _) = self.find_directory(path)?;
        let (position, _) = self.directory_entry(key)?;
        Ok(RomDirectoryId(position))
    }

    #[doc(alias = "ConvertPathToFileId")]
    pub fn file_id(&self, path: &[u8]) -> Result<RomFileId> {
        // Upstream also takes the path apart as the one of a directory here, so a separator at the
        // end is fine.
        let (key, _) = self.find_directory(path)?;
        let (position, _) = self.file_entry(key)?;
        Ok(RomFileId(position))
    }

    pub fn open_file(&self, path: &[u8]) -> Result<RomFileInfo> {
        let (key, _) = self.find_file(path)?;
        let (_, entry) = self.file_entry(key)?;
        Ok(entry.info())
    }

    #[doc(alias = "OpenFile")]
    pub fn open_file_by_id(&self, id: RomFileId) -> Result<RomFileInfo> {
        let (_, entry) = self.files.get_by_position(id.0)?;
        Ok(entry.info())
    }

    /// Starts to list the entries of a directory.
    pub fn find_open(&self, path: &[u8]) -> Result<FindPosition> {
        let (key, _) = self.find_directory(path)?;
        let (_, entry) = self.directory_entry(key)?;
        self.find_position(entry)
    }

    #[doc(alias = "FindOpen")]
    pub fn find_open_by_id(&self, id: RomDirectoryId) -> Result<FindPosition> {
        let (_, entry) = self.directories.get_by_position(id.0)?;
        self.find_position(entry)
    }

    fn find_position(&self, entry: DirectoryEntry) -> Result<FindPosition> {
        Ok(FindPosition {
            next_directory: entry.directory,
            next_file: entry.file,
            directories_left: self.directories.max_element_count()?,
            files_left: self.files.max_element_count()?,
        })
    }

    /// Returns the name of the next directory, or `None` after the last one.
    ///
    /// Upstream fails with [`fs::DBM_FIND_FINISHED`] after the last one.
    pub fn find_next_directory<'n>(
        &self,
        position: &mut FindPosition,
        name: &'n mut [u8; MAX_PATH_LENGTH],
    ) -> Result<Option<&'n [u8]>> {
        if position.next_directory == INVALID_POSITION {
            return Ok(None);
        }
        let (name, entry) = self
            .directories
            .get_named_by_position(position.next_directory, name)?;
        count_down(&mut position.directories_left)?;
        position.next_directory = entry.next;
        Ok(Some(name))
    }

    /// Returns the next file, or `None` after the last one.
    ///
    /// Upstream fails with [`fs::DBM_FIND_FINISHED`] after the last one.
    pub fn find_next_file<'n>(
        &self,
        position: &mut FindPosition,
        name: &'n mut [u8; MAX_PATH_LENGTH],
    ) -> Result<Option<(&'n [u8], RomFileInfo)>> {
        if position.next_file == INVALID_POSITION {
            return Ok(None);
        }
        let (name, entry) = self.files.get_named_by_position(position.next_file, name)?;
        count_down(&mut position.files_left)?;
        position.next_file = entry.next;
        Ok(Some((name, entry.info())))
    }

    /// Returns how many bytes the directories and the files take that this table has added.
    #[doc(alias = "QueryRomFileSystemSize")]
    pub fn total_entry_sizes(&self) -> (i64, i64) {
        (
            self.directories.total_entry_size(),
            self.files.total_entry_size(),
        )
    }

    /// Goes from the directory at `position` with the name `name` to the one that has it.
    #[doc(alias = "GetParent")]
    fn parent_directory<'a>(
        &self,
        position: u32,
        name: EntryName<'a>,
    ) -> Result<(u32, EntryKey<'a>, DirectoryEntry)> {
        let (parent, _) = self.directories.get_by_position(position)?;
        let key = EntryKey {
            parent,
            name: name.parent()?,
        };
        let (position, entry) = self.directory_entry(key)?;
        Ok((position, key, entry))
    }

    #[doc(alias = "FindParentDirectoryRecursive")]
    fn find_parent_directory<'a>(
        &self,
        parser: &mut PathParser<'a>,
    ) -> Result<(u32, EntryKey<'a>, DirectoryEntry)> {
        let mut key = EntryKey {
            parent: ROOT_POSITION,
            name: parser.next_directory_name()?,
        };
        let (mut position, mut entry) = self.directory_entry(key)?;

        while !parser.is_finished() {
            let name = parser.next_directory_name()?;
            if name.is_current_directory() {
                continue;
            }
            if name.is_parent_directory() {
                if position == ROOT_POSITION {
                    return Err(fs::DIRECTORY_UNOBTAINABLE);
                }
                (position, key, entry) = self.parent_directory(key.parent, name)?;
            } else {
                key = EntryKey {
                    parent: position,
                    name,
                };
                (position, entry) = self.directory_entry(key).map_err(|error| {
                    convert(error, fs::DBM_INVALID_OPERATION, fs::DBM_NOT_FOUND.into())
                })?;
            }
        }
        Ok((position, key, entry))
    }

    /// Returns the key of a directory and the directory that has it.
    #[doc(alias("FindDirectoryRecursive", "FindPathRecursive"))]
    fn find_directory<'a>(&self, path: &'a [u8]) -> Result<(EntryKey<'a>, DirectoryEntry)> {
        let mut parser = PathParser::new(path)?;
        let (parent, parent_key, mut entry) = self.find_parent_directory(&mut parser)?;

        let name = parser.directory_name()?;
        let key = if name.is_current_directory() {
            parent_key
        } else if name.is_parent_directory() {
            if parent == ROOT_POSITION {
                return Err(fs::DIRECTORY_UNOBTAINABLE);
            }
            self.parent_directory(parent_key.parent, parent_key.name)?.1
        } else {
            let parent = if name.is_root_directory() {
                ROOT_POSITION
            } else {
                parent
            };
            return Ok((EntryKey { parent, name }, entry));
        };

        if key.parent != ROOT_POSITION {
            (_, _, entry) = self.parent_directory(key.parent, key.name)?;
        }
        Ok((key, entry))
    }

    /// Returns the key of a file and the directory that has it.
    #[doc(alias = "FindFileRecursive")]
    fn find_file<'a>(&self, path: &'a [u8]) -> Result<(EntryKey<'a>, DirectoryEntry)> {
        let mut parser = PathParser::new(path)?;
        let (parent, _, entry) = self.find_parent_directory(&mut parser)?;

        if parser.directory_name()?.is_parent_directory() && parent == ROOT_POSITION {
            return Err(fs::DIRECTORY_UNOBTAINABLE);
        }
        if parser.is_directory_path() {
            return Err(fs::DBM_INVALID_OPERATION);
        }
        let name = parser.file_name()?;
        Ok((EntryKey { parent, name }, entry))
    }

    #[doc(alias = "CheckSameEntryExists")]
    fn check_does_not_exist(&self, key: EntryKey<'_>) -> Result {
        if found(self.directories.get(key))?.is_some() || found(self.files.get(key))?.is_some() {
            return Err(fs::DBM_ALREADY_EXISTS);
        }
        Ok(())
    }

    #[doc(alias = "GetDirectoryEntry")]
    fn directory_entry(&self, key: EntryKey<'_>) -> Result<(u32, DirectoryEntry)> {
        if let Some(directory) = found(self.directories.get(key))? {
            return Ok(directory);
        }
        Err(match found(self.files.get(key))? {
            Some(_) => fs::DBM_INVALID_OPERATION,
            None => fs::DBM_DIRECTORY_NOT_FOUND,
        })
    }

    #[doc(alias = "GetFileEntry")]
    fn file_entry(&self, key: EntryKey<'_>) -> Result<(u32, FileEntry)> {
        if let Some(file) = found(self.files.get(key))? {
            return Ok(file);
        }
        Err(match found(self.directories.get(key))? {
            Some(_) => fs::DBM_INVALID_OPERATION,
            None => fs::DBM_FILE_NOT_FOUND,
        })
    }
}

impl<S: Storage + Clone> HierarchicalRomFileTable<SubStorage<S>> {
    /// Uses the tables of an image.
    ///
    /// Fails with [`fs::INVALID_OFFSET`] or [`fs::INVALID_SIZE`] if `information` has a negative
    /// number. A part that ends after the image fails when it is read.
    pub fn from_image(image: S, information: &RomFileSystemInformation) -> Result<Self> {
        let part = |offset, size| -> Result<_> {
            check_offset_and_size(offset, size)?;
            Ok(SubStorage::new(image.clone(), offset, size))
        };
        Self::new(
            part(
                information.directory_bucket_offset,
                information.directory_bucket_size,
            )?,
            part(
                information.directory_entry_offset,
                information.directory_entry_size,
            )?,
            part(information.file_bucket_offset, information.file_bucket_size)?,
            part(information.file_entry_offset, information.file_entry_size)?,
        )
    }
}

/// Tells an element that is not there from other errors.
fn found<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == fs::DBM_KEY_NOT_FOUND => Ok(None),
        Err(error) => Err(error),
    }
}

fn convert(error: Error, from: Error, to: Error) -> Error {
    if error.code() == from { to } else { error }
}

fn count_down(left: &mut i64) -> Result {
    if *left == 0 {
        return Err(DAMAGED);
    }
    *left -= 1;
    Ok(())
}
