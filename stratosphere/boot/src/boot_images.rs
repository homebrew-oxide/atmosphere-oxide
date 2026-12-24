// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The boot images in the internal storage.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::cell::OnceCell;

use ams_boot::{PAGE_SIZE, aligned};
use ams_fs::{BisPartitionId, FileSystem, RomFsFileSystem, Storage, try_arc, try_box};
use ams_fs_client::{open_bis_partition, open_data_storage};
use ams_mem::StaticMemory;
use ams_ncm::{ContentManager, ContentMetaAttributes, ContentMetaDatabase, RemoteContentManager};
use ams_ncm_types::{
    ApplicationId, ContentInstallType, ContentMetaKey, ContentMetaType, StorageId, SystemDataId,
};
use ams_os::expect_success;
use ams_results::{Result, fs};
use ams_runtime::exosphere;
use ams_sm::ServiceManager;
use ams_smc::HardwareType;
use ams_updater::{BCT_PUBLIC_KEY_SIZE, BootImageUpdateType, Platform, Repaired, Updater};

#[doc(alias = "g_boot_image_work_buffer")]
const WORK_SIZE: usize = 0x1_0000;

/// The files and contents that other modules manage.
struct Contents<'a> {
    services: &'a ServiceManager,
    /// Nothing opens it if there is nothing to check, which is the usual case.
    database: OnceCell<Arc<dyn ContentMetaDatabase>>,
}

impl Contents<'_> {
    fn database(&self) -> Result<&dyn ContentMetaDatabase> {
        if let Some(database) = self.database.get() {
            return Ok(&**database);
        }
        let manager = expect_success(RemoteContentManager::new(self.services));
        let database = manager.open_content_meta_database(StorageId::BUILT_IN_SYSTEM)?;
        Ok(&**self.database.get_or_init(|| database))
    }
}

impl Platform for Contents<'_> {
    fn open_bis_partition(&self, id: BisPartitionId) -> Result<Box<dyn Storage>> {
        let error = fs::ALLOCATION_MEMORY_FAILED_IN_BIS_C;
        Ok(try_box(open_bis_partition(id)?, error)?)
    }

    fn open_system_data(&self, id: SystemDataId) -> Result<Box<dyn FileSystem>> {
        let image = open_data_storage(id.into(), StorageId::BUILT_IN_SYSTEM)?;
        let image = try_arc(image, fs::ALLOCATION_MEMORY_FAILED_IN_DATA_A)?;
        let files = RomFsFileSystem::new(image)?;
        Ok(try_box(files, fs::ALLOCATION_MEMORY_FAILED_IN_DATA_B)?)
    }

    fn list_content_metas(
        &self,
        content_type: ContentMetaType,
        keys: &mut [ContentMetaKey],
    ) -> Result<usize> {
        let application = ApplicationId::INVALID;
        let install_type = ContentInstallType::FULL;
        let count =
            self.database()?
                .list(keys, content_type, application, 0, u64::MAX, install_type)?;
        Ok(count.total)
    }

    fn includes_exfat_driver(&self, key: &ContentMetaKey) -> Result<bool> {
        let attributes = self.database()?.attributes(*key)?;
        Ok(attributes.contains(ContentMetaAttributes::INCLUDES_EX_FAT_DRIVER))
    }

    fn is_rcm_bug_patched(&self) -> bool {
        exosphere::is_rcm_bug_patched()
    }
}

/// Checks the images if an update asked for that, and replaces damaged ones. Returns whether those
/// for the normal start are new.
///
/// Damaged images that it cannot replace do not stop the console, which started with them.
///
/// # Panics
///
/// Panics the second time.
#[doc(alias = "CheckAndRepairBootImages")]
pub fn repair(
    services: &ServiceManager,
    hardware_type: HardwareType,
    custom_public_key: &[u8; BCT_PUBLIC_KEY_SIZE],
) -> bool {
    static WORK: StaticMemory<{ PAGE_SIZE + WORK_SIZE }> = StaticMemory::new();

    let contents = Contents {
        services,
        database: OnceCell::new(),
    };
    let update_type = BootImageUpdateType::from_hardware_type(hardware_type);
    let work: &mut [u8; WORK_SIZE] = aligned(WORK.take(), PAGE_SIZE);
    let result = Updater::new(contents, update_type, custom_public_key, work)
        .and_then(|mut updater| updater.verify_and_repair());
    matches!(result, Ok(Repaired { normal: true, .. }))
}
