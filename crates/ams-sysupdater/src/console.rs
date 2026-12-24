// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;

use ams_fs::{
    BisPartitionId, ContentStorageId, FileSystem, RomFsFileSystem, Storage, try_arc, try_box,
};
use ams_fs_client::{open_content_storage, open_data_storage};
use ams_mitm_core::sd_card;
use ams_ncm::{ContentManager, RemoteContentManager};
use ams_ncm_types::{StorageId, SystemDataId};
use ams_nim::NetworkInstallManager;
use ams_results::{Result, fs};
use ams_settings::SystemSettings;
use ams_smc::HardwareType;
use ams_spl::{Fs, Spl};
use ams_updater::BCT_PUBLIC_KEY_SIZE;

/// What an update needs from the console and from other services.
pub trait Console: Send + Sync {
    fn content_manager(&self) -> Arc<dyn ContentManager>;

    fn network_install_manager(&self) -> &NetworkInstallManager;

    fn settings(&self) -> &SystemSettings;

    fn open_sd_card(&self) -> Result<Arc<dyn FileSystem>>;

    /// Opens the directory with the contents of the system.
    fn open_system_contents(&self) -> Result<Arc<dyn FileSystem>>;

    fn open_bis_partition(&self, id: BisPartitionId) -> Result<Box<dyn Storage>>;

    fn open_system_data(&self, id: SystemDataId) -> Result<Box<dyn FileSystem>>;

    fn hardware_type(&self) -> HardwareType;

    /// Returns whether this is a console for developers.
    fn is_development(&self) -> bool;

    /// Returns whether the boot ROM of the console has no bug that lets others start their programs.
    fn is_rcm_bug_patched(&self) -> bool;

    /// Returns the key in the boot configurations of a boot loader that replaces the one of
    /// Nintendo.
    fn custom_public_key(&self) -> &[u8; BCT_PUBLIC_KEY_SIZE];
}

/// The console that the program runs on.
pub struct Services {
    pub content_manager: Arc<RemoteContentManager>,
    pub network_install_manager: NetworkInstallManager,
    pub settings: SystemSettings,
    pub spl: &'static Spl<Fs>,
    pub custom_public_key: [u8; BCT_PUBLIC_KEY_SIZE],
    pub is_rcm_bug_patched: bool,
}

impl fmt::Debug for Services {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Services").finish_non_exhaustive()
    }
}

impl Console for Services {
    fn content_manager(&self) -> Arc<dyn ContentManager> {
        self.content_manager.clone()
    }

    fn network_install_manager(&self) -> &NetworkInstallManager {
        &self.network_install_manager
    }

    fn settings(&self) -> &SystemSettings {
        &self.settings
    }

    fn open_sd_card(&self) -> Result<Arc<dyn FileSystem>> {
        sd_card::file_system()
    }

    fn open_system_contents(&self) -> Result<Arc<dyn FileSystem>> {
        let file_system = open_content_storage(ContentStorageId::SYSTEM)?;
        let error = fs::ALLOCATION_MEMORY_FAILED_IN_CONTENT_STORAGE_A;
        Ok(try_arc(file_system, error)?)
    }

    fn open_bis_partition(&self, id: BisPartitionId) -> Result<Box<dyn Storage>> {
        let storage = ams_fs_client::open_bis_partition(id)?;
        Ok(try_box(storage, fs::ALLOCATION_MEMORY_FAILED_NEW)?)
    }

    fn open_system_data(&self, id: SystemDataId) -> Result<Box<dyn FileSystem>> {
        let storage = open_data_storage(id.into(), StorageId::BUILT_IN_SYSTEM)?;
        let storage = try_arc(storage, fs::ALLOCATION_MEMORY_FAILED_IN_DATA_A)?;
        let file_system = RomFsFileSystem::new(storage)?;
        Ok(try_box(
            file_system,
            fs::ALLOCATION_MEMORY_FAILED_IN_DATA_B,
        )?)
    }

    fn hardware_type(&self) -> HardwareType {
        self.spl.hardware_type()
    }

    fn is_development(&self) -> bool {
        self.spl.is_development()
    }

    fn is_rcm_bug_patched(&self) -> bool {
        self.is_rcm_bug_patched
    }

    fn custom_public_key(&self) -> &[u8; BCT_PUBLIC_KEY_SIZE] {
        &self.custom_public_key
    }
}
