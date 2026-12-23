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

use bytemuck::{Pod, Zeroable};

pub use file_table::{FindPosition, HierarchicalRomFileTable, RomDirectoryId, RomFileId};
pub use path_tool::MAX_PATH_LENGTH;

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

/// Where the bytes of a file are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RomFileInfo {
    /// Counts from [`RomFileSystemInformation::body_offset`].
    pub offset: i64,
    pub size: i64,
}
