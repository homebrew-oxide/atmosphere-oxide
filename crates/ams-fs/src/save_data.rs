// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What describes save data.

use ams_ncm_types::{ProgramId, open_enums};
use ams_sf::values;
use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

/// The ID of save data on one storage.
#[doc(alias("SystemSaveDataId", "SystemBcatSaveDataId"))]
pub type SaveDataId = u64;

#[doc(alias = "InvalidSystemSaveDataId")]
pub const INVALID_SYSTEM_SAVE_DATA_ID: SaveDataId = 0;

#[doc(alias = "DefaultSaveDataBlockSize")]
pub const DEFAULT_SAVE_DATA_BLOCK_SIZE: i64 = 0x4000;

open_enums! {
    /// Where save data are.
    pub struct SaveDataSpaceId(u8) {
        SYSTEM = 0,
        USER = 1,
        SD_SYSTEM = 2,
        TEMPORARY = 3,
        SD_USER = 4,
        PROPER_SYSTEM = 100,
        SAFE_MODE = 101,
    }

    /// Whose save data they are.
    pub struct SaveDataType(u8) {
        SYSTEM = 0,
        ACCOUNT = 1,
        BCAT = 2,
        DEVICE = 3,
        TEMPORARY = 4,
        CACHE = 5,
        SYSTEM_BCAT = 6,
    }

    pub struct SaveDataRank(u8) {
        PRIMARY = 0,
        SECONDARY = 1,
    }

    /// What is stored next to save data.
    pub struct SaveDataMetaType(u8) {
        NONE = 0,
        THUMBNAIL = 1,
        EXTENSION_CONTEXT = 2,
    }
}

bitflags! {
    /// What happens to save data when the user deletes data.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct SaveDataFlags: u32 {
        const KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA = 1 << 0;
        const KEEP_AFTER_REFURBISHMENT = 1 << 1;
        const KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA_WITHOUT_USER_SAVE_DATA = 1 << 2;
        const NEEDS_SECURE_DELETE = 1 << 3;
        const _ = !0;
    }
}

/// The ID of an account on the console.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct UserId(pub [u64; 2]);

impl UserId {
    #[doc(alias = "InvalidUserId")]
    pub const INVALID: Self = Self([0; 2]);
}

/// What to store next to new save data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct SaveDataMetaInfo {
    pub size: u32,
    pub meta_type: SaveDataMetaType,
    reserved: [u8; 0xB],
}

impl SaveDataMetaInfo {
    pub const fn new(size: u32, meta_type: SaveDataMetaType) -> Self {
        Self {
            size,
            meta_type,
            reserved: [0; 0xB],
        }
    }
}

/// How to create save data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct SaveDataCreationInfo {
    pub size: i64,
    pub journal_size: i64,
    pub block_size: i64,
    pub owner_id: u64,
    pub flags: SaveDataFlags,
    pub space_id: SaveDataSpaceId,
    raw_is_pseudo: u8,
    reserved: [u8; 0x1A],
}

impl SaveDataCreationInfo {
    pub const fn new(
        size: i64,
        journal_size: i64,
        owner_id: u64,
        flags: SaveDataFlags,
        space_id: SaveDataSpaceId,
    ) -> Self {
        Self {
            size,
            journal_size,
            block_size: DEFAULT_SAVE_DATA_BLOCK_SIZE,
            owner_id,
            flags,
            space_id,
            raw_is_pseudo: 0,
            reserved: [0; 0x1A],
        }
    }

    #[doc(alias = "pseudo")]
    pub const fn is_pseudo(&self) -> bool {
        self.raw_is_pseudo != 0
    }

    pub const fn set_pseudo(&mut self, is_pseudo: bool) {
        self.raw_is_pseudo = is_pseudo as u8;
    }
}

/// Finds save data without their ID.
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct SaveDataAttribute {
    pub program_id: ProgramId,
    pub user_id: UserId,
    pub system_save_data_id: SaveDataId,
    pub save_data_type: SaveDataType,
    pub rank: SaveDataRank,
    pub index: u16,
    reserved: [u8; 0x1C],
}

impl SaveDataAttribute {
    #[doc(alias = "Make")]
    pub const fn new(
        program_id: ProgramId,
        save_data_type: SaveDataType,
        user_id: UserId,
        system_save_data_id: SaveDataId,
    ) -> Self {
        Self {
            program_id,
            user_id,
            system_save_data_id,
            save_data_type,
            rank: SaveDataRank::PRIMARY,
            index: 0,
            reserved: [0; 0x1C],
        }
    }

    fn fields(&self) -> (ProgramId, UserId, SaveDataId, u16, SaveDataRank) {
        (
            self.program_id,
            self.user_id,
            self.system_save_data_id,
            self.index,
            self.rank,
        )
    }

    /// Returns whether this comes before `other` in an index, which does not look at the type.
    #[doc(alias = "operator<")]
    pub fn is_before(&self, other: &Self) -> bool {
        self.fields() < other.fields()
    }
}

/// Compares everything but the reserved bytes.
impl PartialEq for SaveDataAttribute {
    fn eq(&self, other: &Self) -> bool {
        self.fields() == other.fields() && self.save_data_type == other.save_data_type
    }
}

impl Eq for SaveDataAttribute {}

/// What the system knows about save data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct SaveDataExtraData {
    pub attribute: SaveDataAttribute,
    pub owner_id: u64,
    pub timestamp: i64,
    pub flags: SaveDataFlags,
    padding: [u8; 4],
    pub available_size: i64,
    pub journal_size: i64,
    pub commit_id: i64,
    unused: [[u8; 0x19]; 0x10],
}

impl Default for SaveDataExtraData {
    fn default() -> Self {
        Self::zeroed()
    }
}

/// Makes the hashes of new save data different from those of all others.
#[doc(alias = "SaveDataHashSalt")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub struct HashSalt(pub [u8; 32]);

const _: () = {
    assert!(size_of::<SaveDataMetaInfo>() == 0x10);
    assert!(size_of::<SaveDataCreationInfo>() == 0x40);
    assert!(size_of::<SaveDataAttribute>() == 0x40);
    assert!(size_of::<SaveDataExtraData>() == 0x200);
};

values!(
    SaveDataFlags,
    UserId,
    SaveDataMetaInfo,
    SaveDataCreationInfo,
    SaveDataAttribute,
    SaveDataExtraData,
    HashSalt,
);
