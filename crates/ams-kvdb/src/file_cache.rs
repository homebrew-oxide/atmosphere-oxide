// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::{
    CreateOption, DirectoryEntryType, FileSystem, OpenMode, Path, PathBuf, WriteOption, try_buffer,
};
use ams_results::{Result, fs, kvdb};
use bytemuck::Pod;

use crate::FileKeyValueStore;

/// The size of the number of keys at the start of the file.
const HEADER_SIZE: usize = size_of::<u32>();

/// The keys in the order of their last use, which are in a file.
#[doc(alias = "LruList")]
struct RecentKeys<K, const CAPACITY: usize> {
    file_system: Arc<dyn FileSystem>,
    path: PathBuf,
    /// The first key is the one that nobody used for the longest time.
    keys: Vec<K>,
}

impl<K: Pod + PartialEq, const CAPACITY: usize> RecentKeys<K, CAPACITY> {
    const FILE_SIZE: usize = HEADER_SIZE + size_of::<K>() * CAPACITY;

    fn create_file(file_system: &dyn FileSystem, path: Path<'_>) -> Result {
        file_system.create_file(path, Self::FILE_SIZE as i64, CreateOption::empty())?;
        file_system.open_file(path, OpenMode::WRITE)?.write(
            0,
            &[0; HEADER_SIZE],
            WriteOption::FLUSH,
        )
    }

    fn open(file_system: Arc<dyn FileSystem>, path: PathBuf) -> Result<Self> {
        let mut data = try_buffer(Self::FILE_SIZE, kvdb::ALLOCATION_FAILED)?;
        file_system
            .open_file(path.as_path(), OpenMode::READ)?
            .read_exact(0, &mut data)?;
        let (count, stored) = data.split_at(HEADER_SIZE);
        let count = bytemuck::pod_read_unaligned::<u32>(count) as usize;
        if count > CAPACITY {
            return Err(kvdb::INVALID_FILESYSTEM_STATE);
        }

        let mut keys = Vec::new();
        keys.try_reserve_exact(CAPACITY)
            .map_err(|_| kvdb::ALLOCATION_FAILED)?;
        let stored = stored.chunks_exact(size_of::<K>()).take(count);
        keys.extend(stored.map(bytemuck::pod_read_unaligned::<K>));
        Ok(Self {
            file_system,
            path,
            keys,
        })
    }

    fn save(&self) -> Result {
        let mut data = try_buffer(Self::FILE_SIZE, kvdb::ALLOCATION_FAILED)?;
        let (count, stored) = data.split_at_mut(HEADER_SIZE);
        count.copy_from_slice(&(self.keys.len() as u32).to_le_bytes());
        for (stored, key) in stored.chunks_exact_mut(size_of::<K>()).zip(&self.keys) {
            stored.copy_from_slice(bytemuck::bytes_of(key));
        }
        self.file_system
            .open_file(self.path.as_path(), OpenMode::WRITE)?
            .write(0, &data, WriteOption::FLUSH)
    }

    /// Removes the last entry with this key.
    fn remove(&mut self, key: &K) -> bool {
        let index = self.keys.iter().rposition(|other| other == key);
        index.map(|index| self.keys.remove(index)).is_some()
    }

    /// Makes the key the last one if it is there.
    #[doc(alias = "Update")]
    fn touch(&mut self, key: &K) -> bool {
        let is_known = self.remove(key);
        if is_known {
            self.keys.push(*key);
        }
        is_known
    }
}

/// A store in files with up to `CAPACITY` keys. When it is full, a new key replaces the one that
/// nobody used for the longest time.
pub struct FileKeyValueCache<K, const CAPACITY: usize> {
    store: FileKeyValueStore,
    recent: RecentKeys<K, CAPACITY>,
}

fn list_path(directory: Path<'_>) -> Result<PathBuf> {
    directory.join(Path::from_static("/lru_list.dat"))
}

fn store_path(directory: Path<'_>) -> Result<PathBuf> {
    directory.join(Path::from_static("/kvs"))
}

/// Returns whether an entry is there. Fails if it is one of another type.
fn exists(
    file_system: &dyn FileSystem,
    path: Path<'_>,
    expected: DirectoryEntryType,
) -> Result<bool> {
    match file_system.entry_type(path) {
        Err(error) if error.code() == fs::PATH_NOT_FOUND => Ok(false),
        Err(error) => Err(error),
        Ok(entry_type) if entry_type == expected => Ok(true),
        Ok(_) => Err(kvdb::INVALID_FILESYSTEM_STATE),
    }
}

impl<K: Pod + PartialEq, const CAPACITY: usize> FileKeyValueCache<K, CAPACITY> {
    /// Creates the files of an empty store in a directory, which must exist.
    #[doc(alias = "CreateNewCache")]
    pub fn create(file_system: &dyn FileSystem, directory: Path<'_>) -> Result {
        RecentKeys::<K, CAPACITY>::create_file(file_system, list_path(directory)?.as_path())?;
        file_system.create_directory(store_path(directory)?.as_path())
    }

    /// Fails with [`NOT_CREATED`](kvdb::NOT_CREATED) if there is no store yet, and with another
    /// error if something is missing.
    #[doc(alias = "ValidateExistingCache")]
    pub fn check(file_system: &dyn FileSystem, directory: Path<'_>) -> Result {
        let list = list_path(directory)?;
        let store = store_path(directory)?;
        let has_list = exists(file_system, list.as_path(), DirectoryEntryType::FILE)?;
        let has_store = exists(file_system, store.as_path(), DirectoryEntryType::DIRECTORY)?;
        match (has_list, has_store) {
            (true, true) => Ok(()),
            (false, false) => Err(kvdb::NOT_CREATED),
            _ => Err(kvdb::INVALID_FILESYSTEM_STATE),
        }
    }

    #[doc(alias = "Initialize")]
    pub fn open(file_system: Arc<dyn FileSystem>, directory: Path<'_>) -> Result<Self> {
        const {
            assert!(
                size_of::<K>() <= FileKeyValueStore::KEY_SIZE_MAX && size_of::<K>() > 0,
                "the key is too large"
            );
        }
        let recent = RecentKeys::open(file_system.clone(), list_path(directory)?)?;
        // The values are next to the list, not in the directory that is there for them. The save
        // data of the system have this layout, so it has to stay.
        let store = FileKeyValueStore::open(file_system, directory)?;
        Ok(Self { store, recent })
    }

    #[doc(alias = "GetCount")]
    pub fn len(&self) -> usize {
        self.recent.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.recent.keys.is_empty()
    }

    #[doc(alias = "GetCapacity")]
    pub const fn capacity(&self) -> usize {
        CAPACITY
    }

    /// Returns all keys. The one that nobody used for the longest time is first.
    #[doc(alias = "GetKey")]
    pub fn keys(&self) -> &[K] {
        &self.recent.keys
    }

    pub fn contains(&self, key: &K) -> bool {
        self.recent.keys.contains(key)
    }

    /// Reads the value of a key and returns its size.
    pub fn get(&mut self, key: &K, value: &mut [u8]) -> Result<usize> {
        self.recent.touch(key);
        self.store.get(bytemuck::bytes_of(key), value)
    }

    /// See [`FileKeyValueStore::get_value`].
    pub fn get_value<V: Pod>(&mut self, key: &K) -> Result<V> {
        self.recent.touch(key);
        self.store.get_value(bytemuck::bytes_of(key))
    }

    #[doc(alias = "GetSize")]
    pub fn value_size(&self, key: &K) -> Result<usize> {
        self.store.value_size(bytemuck::bytes_of(key))
    }

    /// Sets the value of a key. Old keys go until there is enough space.
    pub fn set(&mut self, key: &K, value: &[u8]) -> Result {
        let bytes = bytemuck::bytes_of(key);
        if self.recent.touch(key) {
            // The next step replaces the file in any case.
            let _ = self.store.remove(bytes);
        } else {
            if self.len() == CAPACITY {
                self.remove_oldest_key();
            }
            self.recent.keys.push(*key);
        }

        while let Err(error) = self.store.set(bytes, value) {
            if !fs::NOT_ENOUGH_FREE_SPACE.contains(error) {
                return Err(error);
            }
            if self.len() == 1 {
                self.recent.keys.clear();
                self.recent.save()?;
                return Err(fs::NOT_ENOUGH_FREE_SPACE.into());
            }
            self.remove_oldest_key();
        }
        self.recent.save()
    }

    pub fn remove(&mut self, key: &K) -> Result {
        self.recent.remove(key);
        self.store.remove(bytemuck::bytes_of(key))?;
        self.recent.save()
    }

    #[doc(alias = "RemoveAll")]
    pub fn clear(&mut self) -> Result {
        while !self.is_empty() {
            self.remove_oldest_key();
        }
        self.recent.save()
    }

    fn remove_oldest_key(&mut self) {
        let key = self.recent.keys.remove(0);
        // Without its key, nobody finds the file any more.
        let _ = self.store.remove(bytemuck::bytes_of(&key));
    }
}

impl<K: fmt::Debug, const CAPACITY: usize> fmt::Debug for FileKeyValueCache<K, CAPACITY> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileKeyValueCache")
            .field("keys", &self.recent.keys)
            .finish_non_exhaustive()
    }
}
