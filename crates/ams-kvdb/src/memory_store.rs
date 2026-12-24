// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::alloc::{Allocator, Global};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::{DirectoryEntryType, FileSystem, Path, PathBuf};
use ams_results::{Result, fs, kvdb};
use bytemuck::Pod;

use crate::archive::{ArchiveReader, write_archive};
use crate::{read_file, replace_file};

/// A key and its value.
pub struct Entry<K, A: Allocator = Global> {
    key: K,
    value: Vec<u8, A>,
}

impl<K, A: Allocator> Entry<K, A> {
    #[doc(alias = "GetKey")]
    pub const fn key(&self) -> &K {
        &self.key
    }

    #[doc(alias("GetValue", "GetValuePointer", "GetValueSize"))]
    pub fn value(&self) -> &[u8] {
        &self.value
    }
}

impl<K: fmt::Debug, A: Allocator> fmt::Debug for Entry<K, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("key", &self.key)
            .field("value_size", &self.value.len())
            .finish()
    }
}

/// The file of a store.
struct Archive {
    file_system: Arc<dyn FileSystem>,
    path: PathBuf,
    /// The new file has this path until it is complete. Read-only stores have none.
    temporary_path: Option<PathBuf>,
}

/// A sorted list of keys with values in memory.
///
/// The allocator has the keys and the values, so a store can have its own heap.
///
/// ```
/// use ams_kvdb::MemoryKeyValueStore;
/// use ams_results::kvdb;
///
/// let mut store = MemoryKeyValueStore::<u32>::new(2)?;
/// store.set(&7, b"seven")?;
/// store.set(&3, b"three")?;
/// assert_eq!(store.set(&5, b"five"), Err(kvdb::OUT_OF_KEY_RESOURCE));
/// assert_eq!(store.get(&7), Ok(&b"seven"[..]));
/// assert_eq!(store.get(&5), Err(kvdb::KEY_NOT_FOUND));
/// assert_eq!(store.entries_from(&5)[0].key(), &7);
/// # Ok::<(), ams_results::Error>(())
/// ```
pub struct MemoryKeyValueStore<K, A: Allocator = Global> {
    entries: Vec<Entry<K, A>, A>,
    capacity: usize,
    allocator: A,
    archive: Option<Archive>,
}

impl<K: Pod + Ord> MemoryKeyValueStore<K> {
    /// See [`Self::new_in`].
    pub fn new(capacity: usize) -> Result<Self> {
        Self::new_in(capacity, Global)
    }

    /// See [`Self::open_in`].
    pub fn open(
        file_system: Arc<dyn FileSystem>,
        directory: Path<'_>,
        capacity: usize,
    ) -> Result<Self> {
        Self::open_in(file_system, directory, capacity, Global)
    }

    /// See [`Self::open_read_only_in`].
    pub fn open_read_only(
        file_system: Arc<dyn FileSystem>,
        path: Path<'_>,
        capacity: usize,
    ) -> Result<Self> {
        Self::open_read_only_in(file_system, path, capacity, Global)
    }
}

impl<K: Pod + Ord, A: Allocator + Clone> MemoryKeyValueStore<K, A> {
    /// Makes a store for up to `capacity` keys that has no file.
    pub fn new_in(capacity: usize, allocator: A) -> Result<Self> {
        let mut entries = Vec::new_in(allocator.clone());
        entries
            .try_reserve_exact(capacity)
            .map_err(|_| kvdb::ALLOCATION_FAILED)?;
        Ok(Self {
            entries,
            capacity,
            allocator,
            archive: None,
        })
    }

    /// Makes a store with a file in `directory`, which must exist. It is empty until
    /// [`load`](Self::load).
    #[doc(alias = "Initialize")]
    pub fn open_in(
        file_system: Arc<dyn FileSystem>,
        directory: Path<'_>,
        capacity: usize,
        allocator: A,
    ) -> Result<Self> {
        if file_system.entry_type(directory)? != DirectoryEntryType::DIRECTORY {
            return Err(fs::PATH_NOT_FOUND);
        }
        let path = directory.join(Path::from_static("/imkvdb.arc"))?;
        let temporary_path = directory.join(Path::from_static("/imkvdb.tmp"))?;
        let mut store = Self::new_in(capacity, allocator)?;
        store.archive = Some(Archive {
            file_system,
            path,
            temporary_path: Some(temporary_path),
        });
        Ok(store)
    }

    /// Makes a store for a file that exists. It is empty until [`load`](Self::load).
    #[doc(alias = "InitializeForReadOnlyArchiveFile")]
    pub fn open_read_only_in(
        file_system: Arc<dyn FileSystem>,
        path: Path<'_>,
        capacity: usize,
        allocator: A,
    ) -> Result<Self> {
        if file_system.entry_type(path)? != DirectoryEntryType::FILE {
            return Err(fs::PATH_NOT_FOUND);
        }
        let path = path.to_buf()?;
        let mut store = Self::new_in(capacity, allocator)?;
        store.archive = Some(Archive {
            file_system,
            path,
            temporary_path: None,
        });
        Ok(store)
    }

    /// Replaces all entries with those of the file. Without a file, there are none.
    ///
    /// After an error, the store has the entries before the damage.
    pub fn load(&mut self) -> Result {
        self.entries.clear();
        let archive = self.archive.as_ref().ok_or(fs::INVALID_MOUNT_NAME)?;
        let bytes = match read_file(&archive.file_system, archive.path.as_path()) {
            Err(error) if error.code() == fs::PATH_NOT_FOUND => return Ok(()),
            bytes => bytes?,
        };
        let mut reader = ArchiveReader::new(&bytes)?;
        for _ in 0..reader.entry_count() {
            let (key, value) = reader.read_entry()?;
            let key = bytemuck::try_pod_read_unaligned(key).map_err(|_| kvdb::INVALID_KEY_VALUE)?;
            let value = self.copy(value)?;
            if self.entries.len() == self.capacity {
                return Err(kvdb::OUT_OF_KEY_RESOURCE);
            }
            self.entries.push(Entry { key, value });
        }
        Ok(())
    }

    /// Writes all entries to the file.
    ///
    /// The old file stays until the new one is complete.
    pub fn save(&self) -> Result {
        let bytes = self.to_archive()?;
        let archive = self.archive.as_ref().ok_or(fs::INVALID_MOUNT_NAME)?;
        let temporary_path = archive
            .temporary_path
            .as_ref()
            .ok_or(fs::INVALID_MOUNT_NAME)?
            .as_path();
        let path = archive.path.as_path();
        replace_file(&archive.file_system, temporary_path, &bytes)?;
        // The rename needs a free name. It is fine if there was no file yet.
        let _ = archive.file_system.delete_file(path);
        archive.file_system.rename_file(temporary_path, path)
    }

    /// Like [`save`](Self::save), but first deletes the old file, so there never are two.
    ///
    /// A failure loses the entries of the file.
    pub fn save_destructively(&self) -> Result {
        let bytes = self.to_archive()?;
        let archive = self.archive.as_ref().ok_or(fs::INVALID_MOUNT_NAME)?;
        replace_file(&archive.file_system, archive.path.as_path(), &bytes)
    }

    fn to_archive(&self) -> Result<Vec<u8>> {
        write_archive(
            self.entries
                .iter()
                .map(|entry| (bytemuck::bytes_of(&entry.key), entry.value())),
        )
    }

    fn copy(&self, value: &[u8]) -> Result<Vec<u8, A>> {
        let mut copy = Vec::new_in(self.allocator.clone());
        copy.try_reserve_exact(value.len())
            .map_err(|_| kvdb::ALLOCATION_FAILED)?;
        copy.extend_from_slice(value);
        Ok(copy)
    }

    /// Returns the index of the first entry whose key is not less than `key`.
    ///
    /// Archives of other tools are not always sorted. In those, the keys that this looks at decide
    /// what it finds, so they are the same as for `std::lower_bound`, not `partition_point`.
    fn lower_bound(&self, key: &K) -> usize {
        let mut first = 0;
        let mut count = self.entries.len();
        while count > 0 {
            let half = count / 2;
            if self.entries[first + half].key < *key {
                first += half + 1;
                count -= half + 1;
            } else {
                count = half;
            }
        }
        first
    }

    fn find(&self, key: &K) -> Result<usize> {
        let index = self.lower_bound(key);
        match self.entries.get(index) {
            Some(entry) if entry.key == *key => Ok(index),
            _ => Err(kvdb::KEY_NOT_FOUND),
        }
    }

    /// Sets the value of a key. If there is no memory for the value, the key is gone afterwards.
    pub fn set(&mut self, key: &K, value: &[u8]) -> Result {
        let index = self.lower_bound(key);
        match self.entries.get(index) {
            // A full heap has no room for both values, so the old one goes first.
            Some(entry) if entry.key == *key => {
                self.entries.remove(index);
            }
            _ if self.entries.len() == self.capacity => return Err(kvdb::OUT_OF_KEY_RESOURCE),
            _ => {}
        }
        let entry = Entry {
            key: *key,
            value: self.copy(value)?,
        };
        self.entries.insert(index, entry);
        Ok(())
    }

    #[doc(alias("GetValue", "GetValuePointer", "GetValueSize"))]
    pub fn get(&self, key: &K) -> Result<&[u8]> {
        self.find(key).map(|index| self.entries[index].value())
    }

    #[doc(alias = "GetValuePointer")]
    pub fn get_mut(&mut self, key: &K) -> Result<&mut [u8]> {
        self.find(key)
            .map(|index| self.entries[index].value.as_mut_slice())
    }

    pub fn remove(&mut self, key: &K) -> Result {
        self.find(key).map(|index| {
            self.entries.remove(index);
        })
    }

    /// Returns all entries in the order of their keys.
    pub fn entries(&self) -> &[Entry<K, A>] {
        &self.entries
    }

    /// Returns the entries whose keys are not less than `key`.
    #[doc(alias = "lower_bound")]
    pub fn entries_from(&self, key: &K) -> &[Entry<K, A>] {
        &self.entries[self.lower_bound(key)..]
    }

    #[doc(alias = "GetCount")]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the highest number of keys.
    #[doc(alias = "GetCapacity")]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }
}

impl<K: fmt::Debug, A: Allocator> fmt::Debug for MemoryKeyValueStore<K, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryKeyValueStore")
            .field("entries", &&self.entries[..])
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}
