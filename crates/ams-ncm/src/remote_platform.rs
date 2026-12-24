// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;

use ams_fs::{
    BisPartitionId, ContentAttributes, ContentStorageId, FileSystem, GameCardPartition, QueryId,
    SaveDataAttribute, SaveDataFlags, SaveDataType, UserId, try_arc,
};
use ams_fs_client::{
    GAME_CARD_FILE_SYSTEM_MOUNT_NAME, RemoteFileSystem, ServiceObject, content_storage_mount_name,
    file_system_proxy,
};
use ams_ncm_types::ProgramId;
use ams_os::{expect_success, target_firmware};
use ams_results::{Result, fs, svc};
use ams_sf::TargetFirmware;

use crate::{ContentRoot, Path, Platform, RightsId, StoragePlatform, SystemSaveDataInfo};

/// Uses the file system service.
#[derive(Debug)]
pub struct RemotePlatform {
    is_development: bool,
}

impl RemotePlatform {
    /// `is_development` is whether this is a console for developers.
    pub const fn new(is_development: bool) -> Self {
        Self { is_development }
    }
}

fn shared(file_system: RemoteFileSystem<ServiceObject>) -> Result<Arc<dyn FileSystem>> {
    Ok(try_arc(file_system, fs::ALLOCATION_MEMORY_FAILED)?)
}

fn opened<T: Into<RemoteFileSystem<ServiceObject>>>(
    client: Option<T>,
) -> Result<Arc<dyn FileSystem>> {
    shared(client.ok_or(svc::INVALID_HANDLE)?.into())
}

impl Platform for RemotePlatform {
    fn rights_id(&self, path: &Path, attributes: ContentAttributes) -> Result<RightsId> {
        if target_firmware() < TargetFirmware::V3_0_0 {
            let id = ams_fs_client::rights_id(path.as_bytes(), attributes)?;
            return Ok(RightsId::new(id, 0));
        }
        let (id, key_generation) =
            ams_fs_client::rights_id_and_key_generation(path.as_bytes(), attributes)?;
        Ok(RightsId::new(id, key_generation))
    }

    fn program_id(&self, path: &Path, attributes: ContentAttributes) -> Result<ProgramId> {
        ams_fs_client::program_id(path.as_bytes(), attributes)
    }

    fn open_content_meta(
        &self,
        path: &Path,
        attributes: ContentAttributes,
    ) -> Result<Arc<dyn FileSystem>> {
        shared(ams_fs_client::open_content_meta(
            path.as_bytes(),
            attributes,
        )?)
    }

    fn is_development(&self) -> bool {
        self.is_development
    }
}

impl StoragePlatform for RemotePlatform {
    fn open_content_storage(&self, id: ContentStorageId) -> Result<ContentRoot> {
        // The other partition with contents of the system has no path that services understand.
        if id == ContentStorageId::SYSTEM_0 {
            return Err(fs::INVALID_ARGUMENT.into());
        }
        let common_path = Path::format(format_args!("{}:/", content_storage_mount_name(id)))?;
        let file_system = shared(ams_fs_client::open_content_storage(id)?)?;
        ContentRoot::new(file_system, ams_fs::Path::ROOT, common_path)
    }

    fn open_game_card(&self) -> Result<ContentRoot> {
        let handle = ams_fs_client::game_card_handle()?;
        let partition = GameCardPartition::SECURE;
        let file_system = file_system_proxy().open_game_card_file_system(handle, partition)?;
        let handle = handle.0;
        let common_path = format_args!("{GAME_CARD_FILE_SYSTEM_MOUNT_NAME}S{handle:08x}:/");
        let common_path = Path::format(common_path)?;
        ContentRoot::new(opened(file_system)?, ams_fs::Path::ROOT, common_path)
    }

    fn open_partition(&self, id: BisPartitionId) -> Result<Arc<dyn FileSystem>> {
        let root = ams_fssrv_sf::Path::default();
        opened(file_system_proxy().open_bis_file_system(&root, id)?)
    }

    fn is_signed_partition(&self, partition: &dyn FileSystem) -> bool {
        if target_firmware() < TargetFirmware::V8_0_0 {
            return ams_fs_client::is_signed_system_partition_on_sd_card_valid_deprecated();
        }
        let mut is_valid = [0];
        let query = QueryId::IS_SIGNED_SYSTEM_PARTITION_ON_SD_CARD_VALID;
        match partition.query_entry(&mut is_valid, &[], query, ams_fs::Path::ROOT) {
            Err(error) if fs::UNSUPPORTED_OPERATION.contains(error) => false,
            result => {
                expect_success(result);
                is_valid != [0]
            }
        }
    }

    fn open_save_data(&self, info: &SystemSaveDataInfo) -> Result<Arc<dyn FileSystem>> {
        let attribute = SaveDataAttribute::new(
            ProgramId::INVALID,
            SaveDataType::SYSTEM,
            UserId::INVALID,
            info.id,
        );
        let proxy = file_system_proxy();
        opened(proxy.open_save_data_file_system_by_system_save_data_id(info.space_id, attribute)?)
    }

    fn disable_auto_save_data_creation(&self) {
        ams_fs_client::disable_auto_save_data_creation();
    }

    fn create_save_data(&self, info: &SystemSaveDataInfo, flags: SaveDataFlags) -> Result {
        ams_fs_client::create_system_save_data(
            info.space_id,
            info.id,
            UserId::INVALID,
            0,
            info.size,
            info.size,
            flags,
        )
    }

    fn delete_save_data(&self, info: &SystemSaveDataInfo) -> Result {
        ams_fs_client::delete_save_data_in_space(info.space_id, info.id)
    }

    fn ensure_save_data_flags(&self, info: &SystemSaveDataInfo) -> Result {
        if ams_fs_client::save_data_flags(info.id)? == info.flags {
            return Ok(());
        }
        ams_fs_client::set_save_data_flags(info.id, info.space_id, info.flags)
    }
}
