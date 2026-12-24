// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Installs an update that is prepared.

use alloc::boxed::Box;

use ams_fs::{BisPartitionId, FileSystem, Storage};
use ams_ncm::ContentMetaAttributes;
use ams_ncm::install::PackageSystemUpdateTask;
use ams_ncm_types::{
    ApplicationId, ContentInstallType, ContentMetaKey, ContentMetaType, StorageId, SystemDataId,
};
use ams_os::Mutex;
use ams_results::{Result, updater};
use ams_updater::{BootImageUpdateType, BootModeType, Platform, Updater};

use crate::Console;

#[repr(align(0x1000))]
struct Work([u8; 64 << 10]);

/// The lock also keeps two installations apart.
#[doc(alias = "g_boot_image_update_buffer")]
static WORK: Mutex<Work> = Mutex::new(Work([0; 64 << 10]));

/// Lets the updater use the contents that are installed.
struct BootImages<'a>(&'a dyn Console);

impl Platform for BootImages<'_> {
    fn open_bis_partition(&self, id: BisPartitionId) -> Result<Box<dyn Storage>> {
        self.0.open_bis_partition(id)
    }

    fn open_system_data(&self, id: SystemDataId) -> Result<Box<dyn FileSystem>> {
        self.0.open_system_data(id)
    }

    fn list_content_metas(
        &self,
        content_type: ContentMetaType,
        keys: &mut [ContentMetaKey],
    ) -> Result<usize> {
        let count = self
            .0
            .content_manager()
            .open_content_meta_database(StorageId::BUILT_IN_SYSTEM)?
            .list(
                keys,
                content_type,
                ApplicationId::INVALID,
                0,
                u64::MAX,
                ContentInstallType::FULL,
            )?;
        Ok(count.total)
    }

    fn includes_exfat_driver(&self, key: &ContentMetaKey) -> Result<bool> {
        let manager = self.0.content_manager();
        let database = manager.open_content_meta_database(StorageId::BUILT_IN_SYSTEM)?;
        let attribute = ContentMetaAttributes::INCLUDES_EX_FAT_DRIVER;
        Ok(database.attributes(*key)?.contains(attribute))
    }

    fn is_rcm_bug_patched(&self) -> bool {
        self.0.is_rcm_bug_patched()
    }
}

/// Copies the boot images from the installed package to their places. An update without a package
/// leaves them as they are.
#[doc(alias = "UpdateBootImageImpl")]
fn update_boot_images(updater: &mut Updater<'_, BootImages<'_>>, mode: BootModeType) -> Result {
    let updated = updater
        .boot_image_package_id(mode)
        .and_then(|id| updater.update_from_package(id, mode));
    match updated {
        Err(updater::BOOT_IMAGE_PACKAGE_NOT_FOUND) => {}
        result => result?,
    }
    updater.mark_verified(mode)
}

/// Installs the contents and the boot images. If this stops in the middle, the system checks the
/// boot images at the next start.
#[doc(alias = "ApplyPackageTask")]
pub fn apply(console: &dyn Console, task: &PackageSystemUpdateTask) -> Result {
    let mut work = WORK.lock();
    let mut updater = Updater::new(
        BootImages(console),
        // Upstream does not trust the setting of the system for this.
        BootImageUpdateType::from_hardware_type(console.hardware_type()),
        console.custom_public_key(),
        &mut work.0,
    )?;
    updater.mark_verifying_required(BootModeType::Normal)?;
    updater.mark_verifying_required(BootModeType::Safe)?;
    task.commit()?;
    update_boot_images(&mut updater, BootModeType::Safe)?;
    update_boot_images(&mut updater, BootModeType::Normal)
}
