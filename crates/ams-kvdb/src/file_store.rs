// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::{DirectoryEntryType, FileSystem, OpenMode, Path, PathBuf, try_buffer};
use ams_os::Mutex;
use ams_results::{Error, Result, fs, kvdb};
use bytemuck::Pod;

use crate::{BoundedString, replace_file};

const FILE_NAME_LENGTH_MAX: usize = 0xFF;
const FILE_EXTENSION: &str = ".val";

/// What upstream needs for one entry of the cache. It is a part of the size that users choose.
const CACHE_ENTRY_SIZE: usize = 0x98;

struct CacheEntry {
    key: [u8; FileKeyValueStore::KEY_SIZE_MAX],
    key_size: usize,
    offset: usize,
    value_size: usize,
}

/// The values that were read last, up to a number and a size. When one more does not fit, all go.
#[derive(Default)]
struct Cache {
    entries: Vec<CacheEntry>,
    capacity: usize,
    memory: Vec<u8>,
    used: usize,
}

impl Cache {
    fn new(size: usize, capacity: usize) -> Result<Self> {
        let value_size = capacity
            .checked_mul(CACHE_ENTRY_SIZE)
            .and_then(|entries| size.checked_sub(entries))
            .ok_or(kvdb::BUFFER_INSUFFICIENT)?;
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(capacity)
            .map_err(|_| kvdb::ALLOCATION_FAILED)?;
        Ok(Self {
            entries,
            capacity,
            memory: try_buffer(value_size, kvdb::ALLOCATION_FAILED)?,
            used: 0,
        })
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.used = 0;
    }

    fn get(&self, key: &[u8]) -> Option<&[u8]> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.key[..entry.key_size] == *key)?;
        Some(&self.memory[entry.offset..][..entry.value_size])
    }

    fn insert(&mut self, key: &[u8], value: &[u8]) {
        if value.len() > self.memory.len() || self.capacity == 0 {
            // Even an empty cache has no room for it.
            self.clear();
            return;
        }
        if self.entries.len() == self.capacity || value.len() > self.memory.len() - self.used {
            self.clear();
        }
        let mut entry = CacheEntry {
            key: [0; FileKeyValueStore::KEY_SIZE_MAX],
            key_size: key.len(),
            offset: self.used,
            value_size: value.len(),
        };
        entry.key[..key.len()].copy_from_slice(key);
        self.memory[self.used..][..value.len()].copy_from_slice(value);
        self.used += value.len();
        self.entries.push(entry);
    }

    /// Forgets everything if a key is there that is about to change.
    fn forget(&mut self, key: &[u8]) {
        if self.get(key).is_some() {
            self.clear();
        }
    }
}

/// A store with a file for each value. The name of the file is the key in hexadecimal digits.
pub struct FileKeyValueStore {
    file_system: Arc<dyn FileSystem>,
    directory: PathBuf,
    cache: Mutex<Cache>,
}

impl FileKeyValueStore {
    /// The size of the largest key in bytes.
    #[doc(alias = "MaxKeySize")]
    pub const KEY_SIZE_MAX: usize = (FILE_NAME_LENGTH_MAX - FILE_EXTENSION.len()) / 2;

    /// Uses the files in a directory, which must exist.
    #[doc(alias = "Initialize")]
    pub fn open(file_system: Arc<dyn FileSystem>, directory: Path<'_>) -> Result<Self> {
        Self::open_with_cache(file_system, directory, 0, 0)
    }

    /// Like [`open`](Self::open), but keeps up to `cache_capacity` values in memory.
    ///
    /// `cache_size` counts the values and 0x98 bytes for each of them.
    #[doc(alias = "InitializeWithCache")]
    pub fn open_with_cache(
        file_system: Arc<dyn FileSystem>,
        directory: Path<'_>,
        cache_size: usize,
        cache_capacity: usize,
    ) -> Result<Self> {
        if file_system.entry_type(directory)? != DirectoryEntryType::DIRECTORY {
            return Err(fs::PATH_NOT_FOUND);
        }
        Ok(Self {
            file_system,
            directory: directory.to_buf()?,
            cache: Mutex::new(Cache::new(cache_size, cache_capacity)?),
        })
    }

    /// Reads the value of a key and returns its size.
    pub fn get(&self, key: &[u8], value: &mut [u8]) -> Result<usize> {
        let mut cache = self.cache.lock();
        check_key(key)?;
        if let Some(cached) = cache.get(key)
            && let Some(value) = value.get_mut(..cached.len())
        {
            value.copy_from_slice(cached);
            return Ok(cached.len());
        }

        let file = self
            .file_system
            .open_file(self.path(key)?.as_path(), OpenMode::READ)
            .map_err(key_error)?;
        let value = usize::try_from(file.size()?)
            .ok()
            .and_then(|size| value.get_mut(..size))
            .ok_or(kvdb::BUFFER_INSUFFICIENT)?;
        file.read_exact(0, value)?;
        cache.insert(key, value);
        Ok(value.len())
    }

    /// Reads a value of a fixed size. Fails if the file has less than that or more.
    pub fn get_value<V: Pod>(&self, key: &[u8]) -> Result<V> {
        let mut value = V::zeroed();
        let size = self.get(key, bytemuck::bytes_of_mut(&mut value))?;
        if size < size_of::<V>() {
            return Err(kvdb::INVALID_KEY_VALUE);
        }
        Ok(value)
    }

    /// Returns the size of the value of a key.
    #[doc(alias = "GetSize")]
    pub fn value_size(&self, key: &[u8]) -> Result<usize> {
        let cache = self.cache.lock();
        check_key(key)?;
        if let Some(value) = cache.get(key) {
            return Ok(value.len());
        }
        let file = self
            .file_system
            .open_file(self.path(key)?.as_path(), OpenMode::READ)
            .map_err(key_error)?;
        Ok(usize::try_from(file.size()?).unwrap_or(usize::MAX))
    }

    pub fn set(&self, key: &[u8], value: &[u8]) -> Result {
        let mut cache = self.cache.lock();
        check_key(key)?;
        cache.forget(key);
        replace_file(&self.file_system, self.path(key)?.as_path(), value)
    }

    pub fn remove(&self, key: &[u8]) -> Result {
        let mut cache = self.cache.lock();
        check_key(key)?;
        cache.forget(key);
        self.file_system
            .delete_file(self.path(key)?.as_path())
            .map_err(key_error)
    }

    #[doc(alias = "GetPath")]
    fn path(&self, key: &[u8]) -> Result<PathBuf> {
        let mut name = BoundedString::<{ FILE_NAME_LENGTH_MAX + 1 }>::EMPTY;
        for byte in key {
            name.push_format(format_args!("{byte:02x}"));
        }
        name.push_str(FILE_EXTENSION);
        let mut path = self.directory.as_path().to_buf()?;
        path.append_child(name.as_bytes())?;
        Ok(path)
    }
}

impl fmt::Debug for FileKeyValueStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileKeyValueStore")
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

fn check_key(key: &[u8]) -> Result {
    if key.len() > FileKeyValueStore::KEY_SIZE_MAX {
        return Err(kvdb::OUT_OF_KEY_RESOURCE);
    }
    Ok(())
}

/// Turns the error for a file that is not there into the one for a key.
fn key_error(error: Error) -> Error {
    match error.code() {
        fs::PATH_NOT_FOUND => kvdb::KEY_NOT_FOUND,
        _ => error,
    }
}
