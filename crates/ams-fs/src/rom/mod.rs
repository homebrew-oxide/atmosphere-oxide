// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The tables of directories and files in a RomFS image.
//!
//! An image has a [`RomFileSystemInformation`] at its start, which tells where the four parts of a
//! [`HierarchicalRomFileTable`] are. A file is a [`RomFileInfo`], a range after
//! [`RomFileSystemInformation::body_offset`].

mod file_table;
mod key_value_storage;
mod path_tool;

use ams_results::Result;
use bytemuck::{Pod, Zeroable};

pub use file_table::{FindPosition, HierarchicalRomFileTable, RomDirectoryId, RomFileId};
pub use path_tool::MAX_PATH_LENGTH;

use crate::check_offset_and_size;

/// The header of a RomFS image. All offsets count from the start of the image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct RomFileSystemInformation {
    /// The size of this header.
    pub size: i64,
    pub directory_bucket_offset: i64,
    pub directory_bucket_size: i64,
    pub directory_entry_offset: i64,
    pub directory_entry_size: i64,
    pub file_bucket_offset: i64,
    pub file_bucket_size: i64,
    pub file_entry_offset: i64,
    pub file_entry_size: i64,
    pub body_offset: i64,
}

const _: () = assert!(size_of::<RomFileSystemInformation>() == 0x50);

impl RomFileSystemInformation {
    /// Returns the offsets and sizes of the buckets for directories, the directories, the buckets
    /// for files and the files.
    ///
    /// Fails with [`INVALID_OFFSET`](ams_results::fs::INVALID_OFFSET) or
    /// [`INVALID_SIZE`](ams_results::fs::INVALID_SIZE) if there is a negative number.
    pub fn tables(&self) -> Result<[(i64, i64); 4]> {
        let tables = [
            (self.directory_bucket_offset, self.directory_bucket_size),
            (self.directory_entry_offset, self.directory_entry_size),
            (self.file_bucket_offset, self.file_bucket_size),
            (self.file_entry_offset, self.file_entry_size),
        ];
        for (offset, size) in tables {
            check_offset_and_size(offset, size)?;
        }
        Ok(tables)
    }
}

/// Where the bytes of a file are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RomFileInfo {
    /// Counts from [`RomFileSystemInformation::body_offset`].
    pub offset: i64,
    pub size: i64,
}
