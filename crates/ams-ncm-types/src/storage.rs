// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::values;
use bytemuck::{Pod, Zeroable};

use crate::{ProgramId, open_enums};

open_enums! {
    /// Where contents are.
    #[doc(alias("Card", "BuildInSystem", "BuildInUser"))]
    pub struct StorageId(u8) {
        NONE = 0,
        HOST = 1,
        GAME_CARD = 2,
        BUILT_IN_SYSTEM = 3,
        BUILT_IN_USER = 4,
        SD_CARD = 5,
        ANY = 6,
    }
}

impl StorageId {
    /// Returns whether this names one storage.
    #[doc(alias = "IsUniqueStorage")]
    pub const fn is_unique(self) -> bool {
        !matches!(self, Self::NONE | Self::ANY)
    }

    /// Returns whether contents can be installed there.
    #[doc(alias = "IsInstallableStorage")]
    pub const fn is_installable(self) -> bool {
        matches!(
            self,
            Self::BUILT_IN_SYSTEM | Self::BUILT_IN_USER | Self::SD_CARD | Self::ANY
        )
    }

    /// Returns a name for logs. The SD card has none.
    #[doc(alias = "GetStorageIdString")]
    pub const fn name(self) -> &'static str {
        match self {
            Self::NONE => "None",
            Self::HOST => "Host",
            Self::GAME_CARD => "GameCard",
            Self::BUILT_IN_SYSTEM => "BuiltInSystem",
            Self::BUILT_IN_USER => "BuiltInUser",
            _ => "(unknown)",
        }
    }

    /// Returns the name in reports about the use of the console.
    #[doc(alias = "GetStorageIdStringForPlayReport")]
    pub const fn play_report_name(self) -> &'static str {
        match self {
            Self::GAME_CARD => "Card",
            Self::BUILT_IN_SYSTEM => "BuildInSystem",
            Self::BUILT_IN_USER => "BuildInUser",
            _ => self.name(),
        }
    }
}

/// A program and the storage that has it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ProgramLocation {
    pub program_id: ProgramId,
    pub storage_id: StorageId,
    reserved: [u8; 7],
}

impl ProgramLocation {
    #[doc(alias = "Make")]
    pub const fn new(program_id: ProgramId, storage_id: StorageId) -> Self {
        Self {
            program_id,
            storage_id,
            reserved: [0; 7],
        }
    }
}

const _: () = assert!(size_of::<ProgramLocation>() == 0x10);

values!(ProgramLocation);
