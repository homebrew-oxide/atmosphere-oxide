// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;

use ams_fs::{FileSystem, ensure_directory};
use ams_fssrv::StorageOnNcaCreator;
use ams_ncm::install::{InstallProgressState, PackageSystemUpdateTask, SystemUpdateOptions};
use ams_ncm::meta::FirmwareVariationId;
use ams_ncm::{Path, Platform};
use ams_nim::SystemUpdateTaskId;
use ams_os::Mutex;
use ams_results::{Error, Result, ns};
use ams_settings::{PlatformRegion, SettingsItemKey, SettingsName};
use ams_sf::{CopyHandle, InStruct, Object, ObjectPool, OutCopyHandle};

use crate::async_task::PrepareUpdate;
use crate::content_meta::ContentMetas;
use crate::package::Package;
use crate::transfer_buffer::TransferBuffer;
use crate::{
    Console, IAsyncResult, ISystemUpdateInterface, SystemUpdateProgress, UpdateInformation,
    UpdateValidationInfo, apply,
};

const CONTEXT_DIRECTORY: ams_fs::Path<'static> = ams_fs::Path::from_static("/atmosphere/update");
const CONTEXT_PATH: ams_fs::Path<'static> = ams_fs::Path::from_static("/atmosphere/update/cup.ctx");

static ASYNC_RESULTS: ObjectPool<PrepareUpdate, 1> = ObjectPool::new();

#[derive(Default)]
struct State {
    /// The update that the client has chosen. It stays until the console starts again.
    task: Option<Arc<PackageSystemUpdateTask>>,
    is_requested: bool,
}

/// The service `ams:su`.
pub struct SystemUpdateService {
    console: Arc<dyn Console>,
    platform: Arc<dyn Platform>,
    state: Mutex<State>,
}

impl fmt::Debug for SystemUpdateService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemUpdateService")
            .finish_non_exhaustive()
    }
}

impl SystemUpdateService {
    /// Reads archives with the keys of `creator`.
    pub fn new(console: Arc<dyn Console>, creator: StorageOnNcaCreator) -> Self {
        let platform = Arc::new(ContentMetas::new(console.clone(), creator));
        Self {
            console,
            platform,
            state: Mutex::default(),
        }
    }

    fn package(&self, sd_card: Arc<dyn FileSystem>, path: &Path) -> Result<Package<'_>> {
        Package::new(&*self.platform, sd_card, path)
    }

    /// Returns the update that the client has chosen.
    fn task(&self) -> Result<Arc<PackageSystemUpdateTask>> {
        let task = self.state.lock().task.clone();
        task.ok_or(ns::CARD_UPDATE_NOT_SETUP)
    }

    /// Returns which kind of console this is.
    #[doc(alias("GetFirmwareVariationId", "GetFirmwareVariationSettingName"))]
    fn firmware_variation_id(&self) -> Result<FirmwareVariationId> {
        let settings = self.console.settings();
        let key = match settings.platform_region()? {
            PlatformRegion::GLOBAL => "firmware_variation",
            PlatformRegion::CHINA => "t_firmware_variation",
            region => panic!("unknown region {region:?}"),
        };
        let name = SettingsName::new("ns.systemupdate");
        let mut id = 0;
        let value = core::slice::from_mut(&mut id);
        settings.read_item(&name, &SettingsItemKey::new(key), value)?;
        Ok(FirmwareVariationId(id.into()))
    }

    /// Deletes the update that the system has downloaded, which would use the same storage.
    fn destroy_downloaded_update(&self) -> Result {
        let manager = self.console.network_install_manager();
        let mut id = SystemUpdateTaskId::INVALID;
        match manager.list_system_update_task(core::slice::from_mut(&mut id))? {
            0 => Ok(()),
            _ => manager.destroy_system_update_task(id),
        }
    }

    #[doc(alias("SetupUpdateImpl", "InitializeUpdateTask"))]
    fn set_up(
        &self,
        transfer_memory: CopyHandle,
        transfer_memory_size: u64,
        path: &Path,
        exfat: bool,
        firmware_variation_id: FirmwareVariationId,
    ) -> Result {
        let mut state = self.state.lock();
        if state.task.is_some() {
            return Err(ns::CARD_UPDATE_ALREADY_SETUP);
        }
        self.destroy_downloaded_update()?;

        let buffer = TransferBuffer::map(transfer_memory, transfer_memory_size)?;
        let sd_card = self.console.open_sd_card()?;
        let package = self.package(sd_card.clone(), path)?;
        ensure_directory(&*sd_card, CONTEXT_DIRECTORY)?;
        let task = PackageSystemUpdateTask::from_system_update(
            self.console.content_manager(),
            self.platform.clone(),
            package.root()?,
            sd_card,
            CONTEXT_PATH,
            Box::new(buffer),
            &SystemUpdateOptions {
                requires_ex_fat_driver: exfat,
                firmware_variation_id,
                allows_downgrade: true,
            },
        )?;
        state.task = Some(Arc::new(task));
        Ok(())
    }
}

impl ISystemUpdateInterface for SystemUpdateService {
    fn get_update_information(&self, path: InStruct<'_, Path>) -> Result<UpdateInformation> {
        let sd_card = self.console.open_sd_card()?;
        self.package(sd_card, &path.read())?.information()
    }

    fn validate_update(
        &self,
        path: InStruct<'_, Path>,
    ) -> Result<(u32, u32, UpdateValidationInfo)> {
        let sd_card = self.console.open_sd_card()?;
        let validation = self.package(sd_card, &path.read())?.validate()?;
        Ok((
            Error::raw_result(validation.result),
            Error::raw_result(validation.exfat_result),
            validation.info,
        ))
    }

    fn setup_update(
        &self,
        transfer_memory: CopyHandle,
        transfer_memory_size: u64,
        path: InStruct<'_, Path>,
        exfat: bool,
    ) -> Result {
        let id = self.firmware_variation_id()?;
        let path = path.read();
        self.set_up(transfer_memory, transfer_memory_size, &path, exfat, id)
    }

    fn setup_update_with_variation(
        &self,
        transfer_memory: CopyHandle,
        transfer_memory_size: u64,
        path: InStruct<'_, Path>,
        exfat: bool,
        firmware_variation_id: u32,
    ) -> Result {
        let id = FirmwareVariationId(firmware_variation_id);
        let path = path.read();
        self.set_up(transfer_memory, transfer_memory_size, &path, exfat, id)
    }

    fn request_prepare_update(&self) -> Result<(OutCopyHandle, Object<dyn IAsyncResult>)> {
        let mut state = self.state.lock();
        let task = state.task.clone().ok_or(ns::CARD_UPDATE_NOT_SETUP)?;
        if state.is_requested {
            return Err(ns::PREPARE_CARD_UPDATE_ALREADY_REQUESTED);
        }
        let prepare = PrepareUpdate::start(task)?;
        let event = prepare.event();
        let object = ASYNC_RESULTS.insert(prepare);
        let object = object.ok_or(ns::OUT_OF_MAX_RUNNING_TASK)?;
        state.is_requested = true;
        Ok((event, object))
    }

    fn get_prepare_update_progress(&self) -> Result<SystemUpdateProgress> {
        let progress = self.task()?.progress();
        Ok(SystemUpdateProgress {
            current_size: progress.installed_size,
            total_size: progress.total_size,
        })
    }

    fn has_prepared_update(&self) -> Result<bool> {
        Ok(self.task()?.progress().state == InstallProgressState::DOWNLOADED)
    }

    fn apply_prepared_update(&self) -> Result {
        let task = self.task()?;
        if task.progress().state != InstallProgressState::DOWNLOADED {
            return Err(ns::CARD_UPDATE_NOT_PREPARED);
        }
        apply::apply(&*self.console, &task)
    }
}
