// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What describes contents and where they are.

use core::fmt;

use ams_ncm_types::{ProgramId, open_enums};
use ams_sf::values;
use bytemuck::{Pod, Zeroable};

open_enums! {
    /// A directory with the contents of installed programs.
    pub struct ContentStorageId(u32) {
        SYSTEM = 0,
        USER = 1,
        SD_CARD = 2,
        SYSTEM_0 = 3,
    }

    /// Which file system of a content gets mounted.
    pub struct ContentType(u32) {
        META = 0,
        CONTROL = 1,
        MANUAL = 2,
        LOGO = 3,
        DATA = 4,
    }

    /// [`ContentType`] in messages.
    pub struct FileSystemProxyType(u32) {
        CODE = 0,
        ROM = 1,
        LOGO = 2,
        CONTROL = 3,
        MANUAL = 4,
        META = 5,
        DATA = 6,
        PACKAGE = 7,
        UPDATE_PARTITION = 8,
    }

    pub struct StorageType(i32) {
        SAVE_DATA = 0,
        ROM_FS = 1,
        AUTHORING = 2,
    }

    /// Where accesses are logged.
    pub struct AccessLogMode(u32) {
        NONE = 0,
        LOG = 1,
        SD_CARD = 2,
    }
}

/// The name of the directory in a storage that has the contents.
#[doc(alias = "ContentStorageDirectoryName")]
pub const CONTENT_STORAGE_DIRECTORY_NAME: &str = "Contents";

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct ContentAttributes: u8 {
        const ALL = 0xF;
        const _ = !0;
    }
}

/// Names the ticket for a content.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(C, align(8))]
pub struct RightsId(pub [u8; 0x10]);

impl RightsId {
    #[doc(alias = "InvalidRightsId")]
    pub const INVALID: Self = Self([0; 0x10]);
}

/// Prints 32 digits without dashes.
impl fmt::Display for RightsId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for RightsId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RightsId({self})")
    }
}

/// Proves that the header of a program has the signature of its owner.
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CodeVerificationData {
    pub signature: [u8; 0x100],
    pub target_hash: [u8; 0x20],
    raw_has_data: u8,
    reserved: [u8; 3],
}

impl CodeVerificationData {
    /// Returns whether there is a signature to check.
    pub const fn has_data(&self) -> bool {
        self.raw_has_data != 0
    }

    pub const fn set_has_data(&mut self, has_data: bool) {
        self.raw_has_data = has_data as u8;
    }
}

impl Default for CodeVerificationData {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl fmt::Debug for CodeVerificationData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodeVerificationData")
            .field("has_data", &self.has_data())
            .finish_non_exhaustive()
    }
}

/// A program of an application that has several of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ProgramIndexMapInfo {
    pub program_id: ProgramId,
    pub base_program_id: ProgramId,
    pub program_index: u8,
    padding: [u8; 0xF],
}

impl ProgramIndexMapInfo {
    pub const fn new(program_id: ProgramId, base_program_id: ProgramId, program_index: u8) -> Self {
        Self {
            program_id,
            base_program_id,
            program_index,
            padding: [0; 0xF],
        }
    }
}

const _: () = {
    assert!(size_of::<RightsId>() == 0x10 && align_of::<RightsId>() == 8);
    assert!(size_of::<CodeVerificationData>() == 0x124);
    assert!(align_of::<CodeVerificationData>() == 1);
    assert!(size_of::<ProgramIndexMapInfo>() == 0x20);
};

values!(ContentAttributes, RightsId, ProgramIndexMapInfo);
