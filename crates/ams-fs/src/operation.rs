// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How files and directories are opened, and what can be done with ranges of them.

use ams_ncm_types::open_enums;
use ams_sf::values;
use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

bitflags! {
    /// What an open file is for.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct OpenMode: u32 {
        const READ = 1 << 0;
        const WRITE = 1 << 1;
        /// Writing behind the end makes the file longer.
        const ALLOW_APPEND = 1 << 2;
        const READ_WRITE = Self::READ.bits() | Self::WRITE.bits();
        const ALL = Self::READ_WRITE.bits() | Self::ALLOW_APPEND.bits();
        const _ = !0;
    }

    /// Which entries of a directory are read.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct OpenDirectoryMode: u32 {
        const DIRECTORY = 1 << 0;
        const FILE = 1 << 1;
        const ALL = Self::DIRECTORY.bits() | Self::FILE.bits();
        /// The entries do not need the sizes of the files, which can take long to find.
        const NOT_REQUIRE_FILE_SIZE = 1 << 31;
        const _ = !0;
    }

    /// How a file is created.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct CreateOption: u32 {
        /// The file can be larger than what FAT32 allows. It becomes a directory with parts.
        const BIG_FILE = 1 << 0;
        const _ = !0;
    }

    /// How a file is read. There are no options yet.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct ReadOption: u32 {
        const _ = !0;
    }

    /// How a file is written.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct WriteOption: u32 {
        /// Flush the file after the write.
        #[doc(alias = "HasFlushFlag")]
        const FLUSH = 1 << 0;
        const _ = !0;
    }

    /// How the file system of a computer is mounted.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct MountHostOption: u32 {
        #[doc(alias = "HasPseudoCaseSensitiveFlag")]
        const PSEUDO_CASE_SENSITIVE = 1 << 0;
        const _ = !0;
    }
}

values!(
    OpenMode,
    OpenDirectoryMode,
    CreateOption,
    ReadOption,
    WriteOption,
    MountHostOption,
);

open_enums! {
    /// What an entry of a directory is.
    pub struct DirectoryEntryType(u32) {
        DIRECTORY = 0,
        FILE = 1,
    }

    /// An operation on a range of a file or of a storage.
    pub struct OperationId(i32) {
        FILL_ZERO = 0,
        DESTROY_SIGNATURE = 1,
        INVALIDATE = 2,
        QUERY_RANGE = 3,
        QUERY_UNPREPARED_RANGE = 4,
        QUERY_LAZY_LOAD_COMPLETION_RATE = 5,
        SET_LAZY_LOAD_PRIORITY = 6,
        READ_LAZY_LOAD_FILE_FORCIBLY_FOR_DEBUG = 10001,
    }

    /// A special operation of a file system.
    pub struct QueryId(i32) {
        SET_CONCATENATION_FILE_ATTRIBUTE = 0,
        UPDATE_MAC = 1,
        IS_SIGNED_SYSTEM_PARTITION_ON_SD_CARD_VALID = 2,
        QUERY_UNPREPARED_FILE_INFORMATION = 3,
    }
}

bitflags! {
    /// Which keys decrypt a range.
    #[doc(alias = "AesCtrKeyTypeFlag")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct AesCtrKeyTypes: i32 {
        const INTERNAL_KEY_FOR_SOFTWARE_AES = 1 << 0;
        const INTERNAL_KEY_FOR_HARDWARE_AES = 1 << 1;
        const EXTERNAL_KEY_FOR_HARDWARE_AES = 1 << 2;
        const _ = !0;
    }
}

/// What [`OperationId::QUERY_RANGE`] returns.
#[doc(alias("FileQueryRangeInfo", "StorageQueryRangeInfo"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct QueryRangeInfo {
    pub aes_ctr_key_types: AesCtrKeyTypes,
    pub speed_emulation_types: i32,
    reserved: [[u8; 28]; 2],
}

impl QueryRangeInfo {
    /// Adds what is true for another range.
    pub fn merge(&mut self, other: &Self) {
        self.aes_ctr_key_types |= other.aes_ctr_key_types;
        self.speed_emulation_types |= other.speed_emulation_types;
    }
}

const _: () = assert!(size_of::<QueryRangeInfo>() == 0x40);

values!(QueryRangeInfo);
