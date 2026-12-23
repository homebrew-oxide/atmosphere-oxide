// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use bytemuck::{Pod, Zeroable};

/// A path on the SD card that ends with a zero.
pub type EmummcPath = [u8; 0x80];

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct EmummcBaseConfiguration {
    pub magic: [u8; 4],
    /// One of the constants in [`EmummcConfiguration`].
    pub storage_type: u32,
    pub id: u32,
    pub fs_version: u32,
}

/// Where the system finds the replacement for the eMMC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "EmummcType")]
pub enum EmummcStorage {
    /// The real eMMC.
    None,
    /// A partition of the SD card.
    #[doc(alias = "EmummcPartitionConfiguration")]
    Partition { start_sector: u64 },
    /// Files in a folder on the SD card.
    #[doc(alias = "EmummcFileConfiguration")]
    Files { path: EmummcPath },
}

#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct EmummcConfiguration {
    pub base: EmummcBaseConfiguration,
    storage: EmummcPath,
    /// The folder that replaces the `Nintendo` folder.
    pub directory_path: EmummcPath,
}

const _: () = assert!(size_of::<EmummcConfiguration>() == 0x110);

impl EmummcConfiguration {
    pub const MAGIC: [u8; 4] = *b"EFS0";
    #[doc(alias = "EmummcType_None")]
    pub const TYPE_NONE: u32 = 0;
    #[doc(alias = "EmummcType_Partition")]
    pub const TYPE_PARTITION: u32 = 1;
    #[doc(alias = "EmummcType_File")]
    pub const TYPE_FILES: u32 = 2;

    pub fn new(
        storage: EmummcStorage,
        id: u32,
        fs_version: u32,
        directory_path: EmummcPath,
    ) -> Self {
        let mut data = [0; 0x80];
        let storage_type = match storage {
            EmummcStorage::None => Self::TYPE_NONE,
            EmummcStorage::Partition { start_sector } => {
                data[..8].copy_from_slice(&start_sector.to_le_bytes());
                Self::TYPE_PARTITION
            }
            EmummcStorage::Files { path } => {
                data = path;
                Self::TYPE_FILES
            }
        };
        Self {
            base: EmummcBaseConfiguration {
                magic: Self::MAGIC,
                storage_type,
                id,
                fs_version,
            },
            storage: data,
            directory_path,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.base.magic == Self::MAGIC
    }

    #[doc(alias = "IsEmummcActive")]
    pub fn is_active(&self) -> bool {
        self.is_valid() && self.base.storage_type != Self::TYPE_NONE
    }

    /// Returns nothing if the type is not known.
    pub fn storage(&self) -> Option<EmummcStorage> {
        match self.base.storage_type {
            Self::TYPE_NONE => Some(EmummcStorage::None),
            Self::TYPE_PARTITION => Some(EmummcStorage::Partition {
                start_sector: u64::from_le_bytes(*self.storage.first_chunk().unwrap()),
            }),
            Self::TYPE_FILES => Some(EmummcStorage::Files { path: self.storage }),
            _ => None,
        }
    }
}
