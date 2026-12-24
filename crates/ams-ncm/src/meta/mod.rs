// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Content metas, which list the contents that belong together.
//!
//! There are three kinds. A package has a file with a [`PackagedContentMetaReader`], an unfinished
//! installation an [`InstallContentMetaReader`], and the database a [`ContentMetaReader`]. All have
//! a header, an extended header that depends on the type, the infos of the contents and the infos
//! of other content metas.

mod content;
mod extended_data;
mod file;
mod reader;
mod variation;

use ams_ncm_types::{
    ApplicationId, ContentInstallType, ContentMetaKey, ContentMetaPlatform, ContentMetaType,
    DataPatchId, PatchId, StorageId,
};
use bytemuck::{Pod, Zeroable};

use crate::ContentMetaAttributes;

pub use content::{Digest, InstallContentInfo, InstallState, PackagedContentInfo};
pub use extended_data::{
    DeltaMetaExtendedDataHeader, ExtendedDataSource, FragmentIndicator, FragmentSet,
    PatchDeltaHeader, PatchDeltaHistory, PatchHistoryHeader, PatchMetaExtendedDataHeader,
    PatchMetaExtendedDataReader, UpdateType,
};
pub(crate) use file::find_meta_file;
pub use file::{MetaPart, read_content_meta, read_variation_content_metas, try_read_content_meta};
pub use reader::{
    ContentMetaReader, InstallContentMetaReader, InstallContentMetaWriter, MetaContentInfo,
    MetaHeader, MetaReader, PackagedContentMetaReader,
};
pub use variation::{
    FirmwareVariationId, FirmwareVariationInfo, SystemUpdateMetaExtendedDataReader,
};

/// The header of a content meta in the database. Its key is not part of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ContentMetaHeader {
    pub extended_header_size: u16,
    pub content_count: u16,
    pub content_meta_count: u16,
    pub attributes: ContentMetaAttributes,
    pub platform: ContentMetaPlatform,
}

/// The header of a content meta in a package and in an unfinished installation.
#[doc(alias = "InstallContentMetaHeader")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PackagedContentMetaHeader {
    pub id: u64,
    pub version: u32,
    pub content_type: ContentMetaType,
    pub platform: ContentMetaPlatform,
    pub extended_header_size: u16,
    pub content_count: u16,
    pub content_meta_count: u16,
    pub attributes: ContentMetaAttributes,
    pub storage_id: StorageId,
    pub install_type: ContentInstallType,
    pub committed: u8,
    pub required_download_system_version: u32,
    #[doc(hidden)]
    pub reserved: [u8; 4],
}

/// The header of an unfinished installation.
pub type InstallContentMetaHeader = PackagedContentMetaHeader;

impl PackagedContentMetaHeader {
    pub const fn key(&self) -> ContentMetaKey {
        ContentMetaKey::with_install_type(
            self.id,
            self.version,
            self.content_type,
            self.install_type,
        )
    }
}

impl From<PackagedContentMetaHeader> for ContentMetaHeader {
    fn from(header: PackagedContentMetaHeader) -> Self {
        Self {
            extended_header_size: header.extended_header_size,
            content_count: header.content_count,
            content_meta_count: header.content_meta_count,
            attributes: header.attributes,
            platform: header.platform,
        }
    }
}

/// The extended header of [`ContentMetaType::APPLICATION`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ApplicationMetaExtendedHeader {
    pub patch_id: PatchId,
    pub required_system_version: u32,
    pub required_application_version: u32,
}

/// The extended header of [`ContentMetaType::PATCH`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PatchMetaExtendedHeader {
    pub application_id: ApplicationId,
    pub required_system_version: u32,
    pub extended_data_size: u32,
    #[doc(hidden)]
    pub reserved: [u8; 8],
}

/// The extended header of [`ContentMetaType::ADD_ON_CONTENT`]. Before 15.0.0 it ends before
/// `data_patch_id`.
#[doc(alias = "LegacyAddOnContentMetaExtendedHeader")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct AddOnContentMetaExtendedHeader {
    pub application_id: ApplicationId,
    pub required_application_version: u32,
    pub content_accessibilities: u8,
    #[doc(hidden)]
    pub padding: [u8; 3],
    pub data_patch_id: DataPatchId,
}

/// The extended header of [`ContentMetaType::DELTA`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct DeltaMetaExtendedHeader {
    pub application_id: ApplicationId,
    pub extended_data_size: u32,
    #[doc(hidden)]
    pub padding: u32,
}

/// The extended header of [`ContentMetaType::SYSTEM_UPDATE`]. Old updates have none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct SystemUpdateMetaExtendedHeader {
    pub extended_data_size: u32,
}

const _: () = {
    assert!(size_of::<ContentMetaHeader>() == 8);
    assert!(size_of::<PackagedContentMetaHeader>() == 0x20);
    assert!(core::mem::offset_of!(PackagedContentMetaHeader, reserved) == 0x1C);
    assert!(size_of::<ApplicationMetaExtendedHeader>() == 0x10);
    assert!(size_of::<PatchMetaExtendedHeader>() == 0x18);
    assert!(size_of::<AddOnContentMetaExtendedHeader>() == 0x18);
    assert!(size_of::<DeltaMetaExtendedHeader>() == 0x10);
    assert!(size_of::<SystemUpdateMetaExtendedHeader>() == 4);
};
