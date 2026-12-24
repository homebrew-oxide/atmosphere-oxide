// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;

use ams_fs::{
    FileSystem, FileSystemProxyErrorInfo, GAME_CARD_CID_SIZE, GAME_CARD_DEVICE_ID_SIZE,
    GameCardErrorReportInfo, MMC_CID_SIZE, MMC_EXTENDED_CSD_SIZE, MemoryReportInfo, MmcSpeedMode,
    Path, SD_CARD_CID_SIZE, SaveDataAttribute, SaveDataSpaceId, SaveDataType, SdCardSpeedMode,
    StorageErrorInfo, UserId,
};
use ams_fs_client as client;
use ams_fs_client::{RemoteFileSystem, ServiceObject, file_system_proxy};
use ams_fssystem_fs::{SubDirectoryFileSystem, ensure_directory};
use ams_ncm_types::ProgramId;
use ams_os::target_firmware;
use ams_results::{Result, fs, svc};
use ams_sf::TargetFirmware;

use crate::{ErrorLog, SAVE_DATA, Storages};

#[doc(alias = "AtmosphereErrorReportDirectory")]
const REPORT_DIRECTORY: Path<'static> = Path::from_static("/atmosphere/erpt_reports");

const SPACE_ID: SaveDataSpaceId = SaveDataSpaceId::SYSTEM;

/// The storages of the console.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemStorages;

type SystemFiles = RemoteFileSystem<ServiceObject>;

fn remote(object: Option<impl Into<SystemFiles>>) -> Result<SystemFiles> {
    Ok(object.ok_or(svc::INVALID_HANDLE)?.into())
}

/// Older versions of the system have smaller save data.
#[doc(alias = "ExtendSystemSaveData")]
fn extend_save_data() -> Result {
    let journal_size = client::save_data_journal_size(SAVE_DATA.id)?;
    let size = client::save_data_available_size(SAVE_DATA.id)?;
    let is_too_small = journal_size < SAVE_DATA.journal_size || size < SAVE_DATA.size;
    if is_too_small && target_firmware() >= TargetFirmware::V3_0_0 {
        let (size, journal_size) = (SAVE_DATA.size, SAVE_DATA.journal_size);
        client::extend_save_data(SPACE_ID, SAVE_DATA.id, size, journal_size)?;
    }
    Ok(())
}

fn open_existing_save_data() -> Result<Box<dyn FileSystem>> {
    let attribute = SaveDataAttribute::new(
        ProgramId::INVALID,
        SaveDataType::SYSTEM,
        UserId::INVALID,
        SAVE_DATA.id,
    );
    let file_system = file_system_proxy()
        .open_save_data_file_system_by_system_save_data_id(SPACE_ID, attribute)?;
    Ok(Box::new(remote(file_system)?))
}

fn error_log(
    get: impl FnOnce(&mut [u8]) -> Result<(StorageErrorInfo, usize)>,
) -> Result<(StorageErrorInfo, ErrorLog)> {
    let mut log = ErrorLog::default();
    let (info, size) = get(&mut log.text)?;
    log.size = size;
    Ok((info, log))
}

fn filled<const N: usize>(fill: impl FnOnce(&mut [u8]) -> Result) -> Result<[u8; N]> {
    let mut data = [0; N];
    fill(&mut data)?;
    Ok(data)
}

impl Storages for SystemStorages {
    fn open_save_data(&self) -> Result<Box<dyn FileSystem>> {
        if target_firmware() < TargetFirmware::V21_0_0 {
            client::disable_auto_save_data_creation();
        }
        // The save data also work with their old size.
        let _ = extend_save_data();
        match open_existing_save_data() {
            Err(error) if error.code() == fs::TARGET_NOT_FOUND => {
                client::create_system_save_data(
                    SPACE_ID,
                    SAVE_DATA.id,
                    UserId::INVALID,
                    0,
                    SAVE_DATA.size,
                    SAVE_DATA.journal_size,
                    SAVE_DATA.flags,
                )?;
                open_existing_save_data()
            }
            result => result,
        }
    }

    fn delete_save_data(&self) -> Result {
        client::delete_system_save_data(SPACE_ID, SAVE_DATA.id, UserId::INVALID)
    }

    fn open_report_directory(&self) -> Result<Box<dyn FileSystem>> {
        let sd_card = remote(file_system_proxy().open_sd_card_file_system()?)?;
        ensure_directory(&sd_card, REPORT_DIRECTORY)?;
        Ok(Box::new(SubDirectoryFileSystem::new(
            sd_card,
            REPORT_DIRECTORY,
        )?))
    }

    fn mmc_cid(&self) -> Result<[u8; MMC_CID_SIZE]> {
        filled(client::mmc_cid)
    }

    fn mmc_speed_mode(&self) -> Result<MmcSpeedMode> {
        client::mmc_speed_mode()
    }

    fn mmc_extended_csd(&self) -> Result<[u8; MMC_EXTENDED_CSD_SIZE]> {
        filled(client::mmc_extended_csd)
    }

    fn mmc_patrol_count(&self) -> Result<u32> {
        client::mmc_patrol_count()
    }

    fn take_mmc_error_info(&self) -> Result<(StorageErrorInfo, ErrorLog)> {
        error_log(client::get_and_clear_mmc_error_info)
    }

    fn sd_card_cid(&self) -> Result<[u8; SD_CARD_CID_SIZE]> {
        filled(client::sd_card_cid)
    }

    fn sd_card_speed_mode(&self) -> Result<SdCardSpeedMode> {
        client::sd_card_speed_mode()
    }

    fn sd_card_user_area_size(&self) -> Result<i64> {
        client::sd_card_user_area_size()
    }

    fn sd_card_protected_area_size(&self) -> Result<i64> {
        client::sd_card_protected_area_size()
    }

    fn take_sd_card_error_info(&self) -> Result<(StorageErrorInfo, ErrorLog)> {
        error_log(client::get_and_clear_sd_card_error_info)
    }

    fn is_game_card_inserted(&self) -> bool {
        client::is_game_card_inserted()
    }

    fn game_card_cid(&self) -> Result<[u8; GAME_CARD_CID_SIZE]> {
        client::game_card_cid()
    }

    fn game_card_device_id(&self) -> Result<[u8; GAME_CARD_DEVICE_ID_SIZE]> {
        filled(client::game_card_device_id)
    }

    fn game_card_error_report_info(&self) -> Result<GameCardErrorReportInfo> {
        client::game_card_error_report_info()
    }

    fn take_file_system_proxy_error_info(&self) -> Result<FileSystemProxyErrorInfo> {
        client::get_and_clear_file_system_proxy_error_info()
    }

    fn take_memory_report_info(&self) -> Result<MemoryReportInfo> {
        client::get_and_clear_memory_report_info()
    }
}
