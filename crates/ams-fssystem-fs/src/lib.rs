// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! File systems in images and on top of other file systems.
//!
//! - [`RomFsFileSystem`] and [`PartitionFileSystem`] read images from a storage.
//! - [`DirectorySaveDataFileSystem`] makes a directory behave like save data. Changes stay in a
//!   working copy until they are committed.
//! - [`SubDirectoryFileSystem`] and [`DirectoryRedirectionFileSystem`] change the paths that
//!   another file system gets.
//! - [`external_code`] has the file systems that replace the code of programs.
//!
//! Reads can take a buffer of [`ams_fssystem::PooledBuffer`], so the program has to give memory to
//! the pool first.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod directory_save_data;
pub mod external_code;
mod partition;
mod resolved_path;
mod rom_fs;
mod utility;

pub use ams_fs::{ensure_directory, has_directory, has_file};
pub use directory_save_data::{DirectorySaveDataFileSystem, SaveDataOptions};
pub use partition::{
    HashTarget, PartitionEntry, PartitionFileSystem, PartitionFileSystemMeta, PartitionFormat,
};
pub use resolved_path::{DirectoryRedirectionFileSystem, SubDirectoryFileSystem};
pub use rom_fs::RomFsFileSystem;
pub use utility::*;
