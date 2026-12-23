// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Boot images in the built-in storage.
//!
//! The boot ROM and the boot loader start from fixed places outside of all file systems. The images
//! for them come in a boot image package, which is a system data that the console installs like any
//! other content. [`Updater`] copies the images from the package to their places, and checks that
//! they are still the same.
//!
//! There is a set of images for the normal start and another one for the safe mode. Each has every
//! image twice, and an update writes the second copy first. So one copy can always start, even if
//! the console loses power in between.
//!
//! The boot configuration (BCT) is not a plain copy of the file:
//!
//! - On Erista it gets an encrypted key block (EKS) that belongs to the console.
//! - On Erista an invalid public key stays there, because it makes the console start in recovery
//!   mode on purpose.
//! - On consoles with a certain other public key the first copy is never touched.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod images;
mod package;
mod updater;

use alloc::boxed::Box;

use ams_fs::{BisPartitionId, FileSystem, Storage};
use ams_ncm_types::{ContentMetaKey, ContentMetaType, SystemDataId};
use ams_results::Result;
use ams_smc::HardwareType;

pub use updater::{Repaired, Updater};

#[cfg(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "aes",
    target_feature = "sha2"
))]
use ams_crypto_arm64::Sha256;

#[cfg(not(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "aes",
    target_feature = "sha2"
)))]
type Sha256 = ams_crypto::Sha256;

pub const BCT_SIZE: usize = 0x4000;
pub const EKS_SIZE: usize = 0x4000;
pub const EKS_ENTRY_SIZE: usize = 0x200;

/// The part of an entry that goes into the boot configuration.
pub const EKS_BLOB_SIZE: usize = 0xB0;

/// The public key that the signature of a boot configuration belongs to.
pub const BCT_PUBLIC_KEY_SIZE: usize = 0x100;

/// The kind of images that a console needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootImageUpdateType {
    Erista,
    Mariko,
}

impl BootImageUpdateType {
    /// # Panics
    ///
    /// If the model is unknown.
    #[doc(alias = "GetBootImageUpdateType")]
    pub fn from_hardware_type(model: HardwareType) -> Self {
        match model {
            HardwareType::ICOSA | HardwareType::COPPER => Self::Erista,
            HardwareType::HOAG | HardwareType::IOWA | HardwareType::CALCIO | HardwareType::AULA => {
                Self::Mariko
            }
            _ => panic!("unknown model {model:?}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootModeType {
    Normal,
    Safe,
}

/// What the updater needs from the console.
pub trait Platform {
    #[doc(alias = "fs::OpenBisPartition")]
    fn open_bis_partition(&self, id: BisPartitionId) -> Result<Box<dyn Storage>>;

    #[doc(alias = "fs::MountSystemData")]
    fn open_system_data(&self, id: SystemDataId) -> Result<Box<dyn FileSystem>>;

    /// Lists the installed system contents of a type in ascending order. Returns how many there
    /// are, which can be more than fit into the slice.
    #[doc(alias = "ncm::ContentMetaDatabase::ListContentMeta")]
    fn list_content_metas(
        &self,
        content_type: ContentMetaType,
        keys: &mut [ContentMetaKey],
    ) -> Result<usize>;

    /// Returns whether a content has the attribute that it comes with the driver for exFAT.
    #[doc(alias = "ncm::ContentMetaAttribute_IncludesExFatDriver")]
    fn includes_exfat_driver(&self, key: &ContentMetaKey) -> Result<bool>;

    #[doc(alias = "exosphere::IsRcmBugPatched")]
    fn is_rcm_bug_patched(&self) -> bool;
}
