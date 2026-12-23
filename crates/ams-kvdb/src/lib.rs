// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Stores for keys and values.
//!
//! - [`MemoryKeyValueStore`] keeps everything in memory, in the order of the keys, and has one file
//!   to load it from and save it to.
//! - [`FileKeyValueStore`] has a file for each value, and [`FileKeyValueCache`] such a store that
//!   drops the values that nobody used for the longest time.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod archive;
mod bounded_string;
mod file_cache;
mod file_store;
mod memory_store;

use alloc::vec::Vec;

use ams_fs::{CreateOption, FileSystem, OpenMode, Path, WriteOption, try_buffer};
use ams_results::{Result, kvdb};

pub use bounded_string::BoundedString;
pub use file_cache::FileKeyValueCache;
pub use file_store::FileKeyValueStore;
pub use memory_store::{Entry, MemoryKeyValueStore};

/// Creates a file with these bytes. Replaces the old one, if there is one.
fn replace_file(file_system: &dyn FileSystem, path: Path<'_>, bytes: &[u8]) -> Result {
    // It is fine if there is no such file.
    let _ = file_system.delete_file(path);
    file_system.create_file(path, bytes.len() as i64, CreateOption::empty())?;
    file_system
        .open_file(path, OpenMode::WRITE)?
        .write(0, bytes, WriteOption::FLUSH)
}

fn read_file(file_system: &dyn FileSystem, path: Path<'_>) -> Result<Vec<u8>> {
    let file = file_system.open_file(path, OpenMode::READ)?;
    let size = usize::try_from(file.size()?).map_err(|_| kvdb::ALLOCATION_FAILED)?;
    let mut bytes = try_buffer(size, kvdb::ALLOCATION_FAILED)?;
    file.read_exact(0, &mut bytes)?;
    Ok(bytes)
}
