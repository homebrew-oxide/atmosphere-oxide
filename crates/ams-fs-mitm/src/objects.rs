// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory for the objects that clients have open.

use alloc::boxed::Box;
use alloc::vec::Vec;

use ams_fs::try_box;
use ams_fssrv_adapters::{
    DirectoryInterfaceAdapter, FileInterfaceAdapter, FileSystemObjectFactory,
};
use ams_fssrv_sf::{IDirectory, IFile};
use ams_os::Mutex;
use ams_results::{Error, fs};
use ams_sf::{Object, ObjectPool};

/// The error for clients when the heap is full.
pub(crate) const NO_MEMORY: Error = fs::ALLOCATION_MEMORY_FAILED_ALLOCATE_SHARED;

const BLOCK_SIZE: usize = 32;

type Block<T> = ObjectPool<T, BLOCK_SIZE>;

/// Objects on the heap, so that only its size limits how many there are.
///
/// The memory of objects that are gone stays for the next ones.
pub(crate) struct Objects<T: 'static>(Mutex<Vec<&'static Block<T>>>);

impl<T: Send + Sync + 'static> Objects<T> {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// Calls `insert` with a pool that has room for an object. Returns `None` if the heap is full.
    pub fn insert_with<I: ?Sized>(
        &self,
        insert: impl FnOnce(&'static Block<T>) -> Option<Object<I>>,
    ) -> Option<Object<I>> {
        // Nobody else can take the room before `insert` does, because that needs the lock.
        let mut blocks = self.0.lock();
        let with_room = blocks.iter().find(|block| block.len() < BLOCK_SIZE);
        let block = match with_room {
            Some(block) => *block,
            None => {
                blocks.try_reserve(1).ok()?;
                let block: &'static Block<T> =
                    Box::leak(try_box(ObjectPool::new(), NO_MEMORY).ok()?);
                blocks.push(block);
                block
            }
        };
        insert(block)
    }
}

/// The files and directories that clients have open.
pub(crate) struct OpenFiles {
    files: Objects<FileInterfaceAdapter>,
    directories: Objects<DirectoryInterfaceAdapter>,
}

impl OpenFiles {
    pub const fn new() -> Self {
        Self {
            files: Objects::new(),
            directories: Objects::new(),
        }
    }
}

impl FileSystemObjectFactory for OpenFiles {
    fn create_file(&'static self, file: FileInterfaceAdapter) -> Option<Object<dyn IFile>> {
        self.files.insert_with(|block| block.insert(file))
    }

    fn create_directory(
        &'static self,
        directory: DirectoryInterfaceAdapter,
    ) -> Option<Object<dyn IDirectory>> {
        self.directories
            .insert_with(|block| block.insert(directory))
    }
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;

    use ams_fs::MemoryStorage;
    use ams_fssrv_adapters::StorageInterfaceAdapter;
    use ams_fssrv_sf::IStorage;

    use super::*;

    #[test]
    fn the_memory_of_objects_is_used_again() {
        static STORAGES: Objects<StorageInterfaceAdapter> = Objects::new();
        const COUNT: usize = 5000;

        let blocks = || STORAGES.0.lock().len();
        for _ in 0..3 {
            let storage = |size| {
                let storage = Arc::new(MemoryStorage::new(alloc::vec![0; size]));
                let adapter = StorageInterfaceAdapter::new(storage);
                STORAGES.insert_with(|block| block.insert(adapter))
            };
            let mut objects: Vec<Object<dyn IStorage>> =
                (0..COUNT).map(|size| storage(size).unwrap()).collect();
            assert_eq!(blocks(), COUNT.div_ceil(BLOCK_SIZE));
            let has_size =
                |(size, object): (usize, &Object<dyn IStorage>)| object.size() == Ok(size as i64);
            assert!(objects.iter().enumerate().all(has_size));

            // The place of one that is gone is free again.
            objects.swap_remove(COUNT / 2);
            objects.push(storage(1).unwrap());
            assert_eq!(blocks(), COUNT.div_ceil(BLOCK_SIZE));
        }
    }
}
