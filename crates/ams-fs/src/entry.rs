// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_sf::values;
use bytemuck::{Pod, Zeroable};

use crate::DirectoryEntryType;
use crate::path::ENTRY_NAME_LENGTH_MAX;

/// A file or a directory in a directory.
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct DirectoryEntry {
    raw_name: [u8; ENTRY_NAME_LENGTH_MAX + 1],
    padding: [u8; 3],
    raw_entry_type: i8,
    padding2: [u8; 3],
    pub file_size: i64,
}

const _: () = {
    assert!(size_of::<DirectoryEntry>() == 0x310);
    assert!(core::mem::offset_of!(DirectoryEntry, raw_entry_type) == 0x304);
    assert!(core::mem::offset_of!(DirectoryEntry, file_size) == 0x308);
};

impl DirectoryEntry {
    /// Makes an entry. A name that is too long gets cut.
    pub fn new(name: &[u8], entry_type: DirectoryEntryType, file_size: i64) -> Self {
        let mut entry = Self {
            raw_entry_type: entry_type.0 as i8,
            file_size,
            ..Self::zeroed()
        };
        let length = name.len().min(ENTRY_NAME_LENGTH_MAX);
        entry.raw_name[..length].copy_from_slice(&name[..length]);
        entry
    }

    /// Returns the name without the zeros after it.
    pub fn name(&self) -> &[u8] {
        let length = self.raw_name.iter().position(|&byte| byte == 0);
        &self.raw_name[..length.unwrap_or(ENTRY_NAME_LENGTH_MAX)]
    }

    pub fn entry_type(&self) -> DirectoryEntryType {
        DirectoryEntryType(self.raw_entry_type as u32)
    }
}

impl Default for DirectoryEntry {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl fmt::Debug for DirectoryEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectoryEntry")
            .field("name", &format_args!("\"{}\"", self.name().escape_ascii()))
            .field("entry_type", &self.entry_type())
            .field("file_size", &self.file_size)
            .finish()
    }
}

/// When a file was created, changed and used, in seconds since 1970.
#[doc(alias = "FileTimeStampRaw")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FileTimeStamp {
    pub create: i64,
    pub modify: i64,
    pub access: i64,
    raw_is_local_time: u8,
    padding: [u8; 7],
}

const _: () = assert!(size_of::<FileTimeStamp>() == 0x20);

impl FileTimeStamp {
    pub const fn new(create: i64, modify: i64, access: i64, is_local_time: bool) -> Self {
        Self {
            create,
            modify,
            access,
            raw_is_local_time: is_local_time as u8,
            padding: [0; 7],
        }
    }

    pub const fn is_local_time(&self) -> bool {
        self.raw_is_local_time != 0
    }
}

values!(FileTimeStamp);
