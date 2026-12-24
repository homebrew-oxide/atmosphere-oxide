// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;

use ams_fs::{CreateOption, File, OpenMode, Path, PathBuf, WriteOption};
use ams_ncm_types::PlaceHolderId;
use ams_os::Mutex;
use ams_results::{Error, Result, fs, ncm};

use super::layout::PlaceHolderLayout;
use crate::ContentRoot;

pub const DIRECTORY: Path<'static> = Path::from_static("/placehld");

const MAX_CACHE_ENTRIES: usize = 2;

/// A file, and the error that everything returns after it happened once.
struct OpenFile {
    file: Box<dyn File>,
    error: Option<Error>,
}

impl OpenFile {
    #[doc(alias = "UpdateLastResult")]
    fn change(&mut self, change: impl FnOnce(&dyn File) -> Result) -> Result {
        if let Some(error) = self.error {
            return Err(error);
        }
        let result = change(&*self.file);
        // The user can delete something and try again.
        self.error = result
            .err()
            .filter(|&error| !fs::NOT_ENOUGH_FREE_SPACE.contains(error));
        result
    }

    fn size(&self) -> Result<i64> {
        match self.error {
            Some(error) => Err(error),
            None => self.file.size(),
        }
    }
}

struct CacheEntry {
    id: PlaceHolderId,
    file: OpenFile,
    counter: u64,
}

impl CacheEntry {
    fn close(mut self) {
        // The writes are done for the caller, so there is nobody to tell about a failure.
        let _ = self.file.change(|file| file.flush());
    }
}

#[derive(Default)]
struct Cache {
    entries: [Option<CacheEntry>; MAX_CACHE_ENTRIES],
    next_counter: u64,
}

impl Cache {
    fn take(&mut self, id: PlaceHolderId) -> Option<CacheEntry> {
        self.entries
            .iter_mut()
            .find_map(|entry| entry.take_if(|entry| entry.id == id))
    }

    fn store(&mut self, id: PlaceHolderId, file: OpenFile) {
        let newest = |entry: &Option<CacheEntry>| entry.as_ref().map(|entry| entry.counter);
        let index = self
            .entries
            .iter()
            .position(Option::is_none)
            .or_else(|| (0..MAX_CACHE_ENTRIES).max_by_key(|&index| newest(&self.entries[index])))
            .unwrap_or(0);
        let counter = self.next_counter;
        self.next_counter += 1;
        if let Some(old) = self.entries[index].replace(CacheEntry { id, file, counter }) {
            old.close();
        }
    }
}

fn not_found(error: Error) -> Error {
    match error.code() {
        fs::PATH_NOT_FOUND => ncm::PLACE_HOLDER_NOT_FOUND,
        _ => error,
    }
}

/// The files of placeholders. The last ones stay open, because an installation writes many pieces.
#[doc(alias = "PlaceHolderAccessor")]
pub struct PlaceHolderFiles {
    root: ContentRoot,
    layout: PlaceHolderLayout,
    delay_flush: bool,
    cache: Mutex<Cache>,
}

impl PlaceHolderFiles {
    pub fn new(root: ContentRoot, layout: PlaceHolderLayout, delay_flush: bool) -> Self {
        Self {
            root,
            layout,
            delay_flush,
            cache: Mutex::new(Cache::default()),
        }
    }

    pub const fn layout(&self) -> PlaceHolderLayout {
        self.layout
    }

    #[doc(alias = "MakePath")]
    fn path(&self, id: PlaceHolderId) -> Result<PathBuf> {
        self.layout.path("/placehld", id)
    }

    /// Returns the path of a file that is not open any more.
    #[doc(alias = "GetPath")]
    pub fn closed_path(&self, id: PlaceHolderId) -> Result<PathBuf> {
        if let Some(entry) = self.cache.lock().take(id) {
            entry.close();
        }
        self.path(id)
    }

    #[doc(alias = "EnsurePlaceHolderDirectory")]
    pub fn ensure_directory(&self, id: PlaceHolderId) -> Result {
        self.root.ensure_parent_directory(self.path(id)?.as_path())
    }

    pub fn has(&self, id: PlaceHolderId) -> Result<bool> {
        self.root.has_file(self.path(id)?.as_path())
    }

    #[doc(alias = "CreatePlaceHolderFile")]
    pub fn create(&self, id: PlaceHolderId, size: i64) -> Result {
        self.ensure_directory(id)?;
        let path = self.root.resolve(self.closed_path(id)?.as_path())?;
        self.root
            .file_system()?
            .create_file(path.as_path(), size, CreateOption::BIG_FILE)
            .map_err(|error| match error.code() {
                fs::PATH_ALREADY_EXISTS => ncm::PLACE_HOLDER_ALREADY_EXISTS,
                _ => error,
            })
    }

    #[doc(alias = "DeletePlaceHolderFile")]
    pub fn delete(&self, id: PlaceHolderId) -> Result {
        let path = self.root.resolve(self.closed_path(id)?.as_path())?;
        self.root
            .file_system()?
            .delete_file(path.as_path())
            .map_err(not_found)
    }

    fn open(&self, id: PlaceHolderId) -> Result<OpenFile> {
        if let Some(entry) = self.cache.lock().take(id) {
            return Ok(entry.file);
        }
        let file = self
            .root
            .open_file(self.path(id)?.as_path(), OpenMode::WRITE)
            .map_err(not_found)?;
        Ok(OpenFile { file, error: None })
    }

    #[doc(alias = "WritePlaceHolderFile")]
    pub fn write(&self, id: PlaceHolderId, offset: i64, data: &[u8]) -> Result {
        let option = if self.delay_flush {
            WriteOption::FLUSH
        } else {
            WriteOption::empty()
        };
        let mut file = self.open(id)?;
        let result = file.change(|file| file.write(offset, data, option));
        self.cache.lock().store(id, file);
        result
    }

    #[doc(alias = "SetPlaceHolderFileSize")]
    pub fn set_size(&self, id: PlaceHolderId, size: i64) -> Result {
        self.open(id)?.change(|file| file.set_size(size))
    }

    #[doc(alias = "TryGetPlaceHolderFileSize")]
    pub fn size(&self, id: PlaceHolderId) -> Result<i64> {
        let mut cache = self.cache.lock();
        if let Some(entry) = cache.take(id) {
            let size = entry.file.size();
            cache.store(id, entry.file);
            return size;
        }
        drop(cache);
        self.root
            .open_file(self.path(id)?.as_path(), OpenMode::READ)?
            .size()
    }

    /// Writes everything to the storage and closes all files.
    #[doc(alias = "InvalidateAll")]
    pub fn close_all(&self) {
        let mut cache = self.cache.lock();
        for entry in cache.entries.iter_mut().filter_map(Option::take) {
            entry.close();
        }
    }
}

impl Drop for PlaceHolderFiles {
    fn drop(&mut self) {
        self.close_all();
    }
}
