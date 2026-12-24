// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Paths, storages, file systems and the types that describe them.
//!
//! [`Storage`], [`File`], [`Directory`] and [`FileSystem`] are traits. Whatever implements them can
//! be used directly or be given to others in a `Box` or an `Arc`. Nothing here needs a service or a
//! table of mounted file systems.
//!
//! ```
//! use ams_fs::{MemoryStorage, Storage, SubStorage};
//!
//! let storage = SubStorage::new(MemoryStorage::new(*b"some bytes"), 5, 5);
//! let mut bytes = [0; 5];
//! storage.read(0, &mut bytes)?;
//! assert_eq!(&bytes, b"bytes");
//! # Ok::<(), ams_results::Error>(())
//! ```

#![no_std]
#![forbid(unsafe_code)]
// For allocations that return an error.
#![feature(allocator_ext)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod buffer_manager;
mod content;
mod device;
mod directories;
mod entry;
mod event_notifier;
mod file_storage;
mod file_system;
mod memory;
mod memory_storage;
mod operation;
pub mod path;
mod read_only;
mod report;
pub mod rom;
mod rom_fs;
mod save_data;
mod storage;
mod sub_storage;

pub use buffer_manager::{BufferAttribute, BufferManager, CacheHandle};
pub use content::*;
pub use device::*;
pub use directories::{ensure_directory, has_directory, has_file};
pub use entry::{DirectoryEntry, FileTimeStamp};
pub use event_notifier::EventNotifier;
pub use file_storage::FileStorage;
pub use file_system::{Directory, File, FileSystem, dry_read, dry_set_size, dry_write};
pub use memory::{try_arc, try_box, try_buffer};
pub use memory_storage::MemoryStorage;
pub use operation::*;
pub use path::{Path, PathBuf, PathFlags};
pub use read_only::ReadOnlyFileSystem;
pub use report::*;
pub use rom_fs::RomFsFileSystem;
pub use save_data::*;
pub use storage::{
    ReadOnlyStorage, Storage, StorageForBatchRead, check_access_range, check_offset_and_size,
    check_offset_and_size_with,
};
pub use sub_storage::SubStorage;
