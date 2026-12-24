// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cmp::Ordering;

use ams_sf::values;
use bytemuck::{Pod, Zeroable};

use crate::{
    ApplicationId, DeltaId, PatchId, StorageId, SystemDataId, SystemProgramId, SystemUpdateId,
    open_enums,
};

open_enums! {
    /// What a set of contents is.
    pub struct ContentMetaType(u8) {
        UNKNOWN = 0x00,
        SYSTEM_PROGRAM = 0x01,
        SYSTEM_DATA = 0x02,
        SYSTEM_UPDATE = 0x03,
        BOOT_IMAGE_PACKAGE = 0x04,
        BOOT_IMAGE_PACKAGE_SAFE = 0x05,
        APPLICATION = 0x80,
        PATCH = 0x81,
        ADD_ON_CONTENT = 0x82,
        DELTA = 0x83,
        DATA_PATCH = 0x84,
    }

    /// The console that contents are for.
    pub struct ContentMetaPlatform(u8) {
        NX = 0,
    }

    /// How much of a set of contents is installed.
    pub struct ContentInstallType(u8) {
        FULL = 0,
        FRAGMENT_ONLY = 1,
        UNKNOWN = 7,
    }
}

impl ContentMetaType {
    /// Returns the name in the directories of contents on a computer. Only the types of
    /// applications have one.
    #[doc(alias = "GetContentMetaTypeString")]
    pub const fn name(self) -> &'static str {
        match self {
            Self::APPLICATION => "Application",
            Self::PATCH => "Patch",
            Self::ADD_ON_CONTENT => "AddOnContent",
            Self::DATA_PATCH => "DataPatch",
            _ => "(unknown)",
        }
    }
}

/// Names one version of a set of contents.
///
/// Comparisons ignore the padding. Other programs do not always clear it, neither in messages nor in
/// the databases that they write.
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct ContentMetaKey {
    pub id: u64,
    pub version: u32,
    pub content_type: ContentMetaType,
    pub install_type: ContentInstallType,
    padding: [u8; 2],
}

impl ContentMetaKey {
    /// Makes a key for contents that are installed completely.
    #[doc(alias = "Make")]
    pub const fn new(id: u64, version: u32, content_type: ContentMetaType) -> Self {
        Self::with_install_type(id, version, content_type, ContentInstallType::FULL)
    }

    pub const fn with_install_type(
        id: u64,
        version: u32,
        content_type: ContentMetaType,
        install_type: ContentInstallType,
    ) -> Self {
        Self {
            id,
            version,
            content_type,
            install_type,
            padding: [0; 2],
        }
    }

    #[doc(alias = "MakeUnknownType")]
    pub const fn unknown_type(id: u64, version: u32) -> Self {
        Self::new(id, version, ContentMetaType::UNKNOWN)
    }

    pub const fn system_program(id: SystemProgramId, version: u32) -> Self {
        Self::new(id.0, version, ContentMetaType::SYSTEM_PROGRAM)
    }

    pub const fn system_data(id: SystemDataId, version: u32) -> Self {
        Self::new(id.0, version, ContentMetaType::SYSTEM_DATA)
    }

    pub const fn system_update(id: SystemUpdateId, version: u32) -> Self {
        Self::new(id.0, version, ContentMetaType::SYSTEM_UPDATE)
    }

    pub const fn application(id: ApplicationId, version: u32) -> Self {
        Self::new(id.0, version, ContentMetaType::APPLICATION)
    }

    pub const fn patch(id: PatchId, version: u32) -> Self {
        Self::new(id.0, version, ContentMetaType::PATCH)
    }

    pub const fn delta(id: DeltaId, version: u32) -> Self {
        Self::new(id.0, version, ContentMetaType::DELTA)
    }
}

impl Ord for ContentMetaKey {
    fn cmp(&self, other: &Self) -> Ordering {
        let parts = |key: &Self| (key.id, key.version, key.content_type, key.install_type);
        parts(self).cmp(&parts(other))
    }
}

impl PartialOrd for ContentMetaKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for ContentMetaKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for ContentMetaKey {}

/// A key together with the application that the contents belong to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ApplicationContentMetaKey {
    pub key: ContentMetaKey,
    pub application_id: ApplicationId,
}

/// A key together with the storage that has the contents.
///
/// Comparisons ignore the reserved bytes, like those of [`ContentMetaKey`].
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct StorageContentMetaKey {
    pub key: ContentMetaKey,
    pub storage_id: StorageId,
    reserved: [u8; 7],
}

impl StorageContentMetaKey {
    pub const fn new(key: ContentMetaKey, storage_id: StorageId) -> Self {
        Self {
            key,
            storage_id,
            reserved: [0; 7],
        }
    }
}

impl Ord for StorageContentMetaKey {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.key, self.storage_id).cmp(&(other.key, other.storage_id))
    }
}

impl PartialOrd for StorageContentMetaKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for StorageContentMetaKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for StorageContentMetaKey {}

const _: () = {
    assert!(size_of::<ContentMetaKey>() == 0x10);
    assert!(size_of::<ApplicationContentMetaKey>() == 0x18);
    assert!(size_of::<StorageContentMetaKey>() == 0x18);
};

values!(
    ContentMetaKey,
    ApplicationContentMetaKey,
    StorageContentMetaKey
);
