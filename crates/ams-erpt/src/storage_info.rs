// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Adds what the file system server knows about the storages to a report.

use core::fmt::Write;

use ams_fs::{
    FatError, GAME_CARD_CID_SIZE, GAME_CARD_DEVICE_ID_SIZE, MMC_CID_SIZE,
    MMC_EXTENDED_CSD_OFFSET_DEVICE_LIFE_TIME_ESTIMATE_TYPE_A,
    MMC_EXTENDED_CSD_OFFSET_DEVICE_LIFE_TIME_ESTIMATE_TYPE_B, MMC_EXTENDED_CSD_OFFSET_PRE_EOL_INFO,
    MmcSpeedMode, SD_CARD_CID_SIZE, SdCardSpeedMode, StorageErrorInfo, clear_mmc_cid_serial_number,
    clear_sd_card_cid_serial_number,
};
use ams_results::Result;

use crate::platform::{TextWriter, until_zero};
use crate::record::Contexts;
use crate::{CategoryId, ContextRecord, ErrorLog, FieldId, Storages};

/// Every category in this module.
const CATEGORIES: [CategoryId; 20] = [
    CategoryId::NAND_TYPE_INFO,
    CategoryId::NAND_SPEED_MODE_INFO,
    CategoryId::NAND_EXTENDED_CSD,
    CategoryId::NAND_PATROL_INFO,
    CategoryId::NAND_ERROR_INFO,
    CategoryId::NAND_DRIVER_LOG,
    CategoryId::MICRO_SD_TYPE_INFO,
    CategoryId::MICRO_SD_SPEED_MODE_INFO,
    CategoryId::SD_CARD_SIZE_SPEC,
    CategoryId::SD_CARD_ACTIVATION_INFO,
    CategoryId::SD_CARD_ERROR_INFO,
    CategoryId::SD_CARD_DRIVER_LOG,
    CategoryId::GAME_CARD_CID_INFO,
    CategoryId::GAME_CARD_ERROR_INFO,
    CategoryId::GAME_CARD_DETAILED_ERROR_INFO,
    CategoryId::GAME_CARD_LOG_INFO,
    CategoryId::FS_PROXY_ERROR_INFO,
    CategoryId::FS_PROXY_ERROR_INFO2,
    CategoryId::FS_PROXY_ERROR_INFO3,
    CategoryId::FS_MEMORY_INFO,
];

/// Forgets everything that [`submit`] can submit.
#[doc(alias = "ClearFsInfo")]
pub(crate) fn clear(contexts: &mut Contexts) {
    for category in CATEGORIES {
        contexts.clear(category);
    }
}

/// Asks for everything. What the file system server does not tell is not in the report.
#[doc(alias = "SubmitFsInfo")]
pub(crate) fn submit(contexts: &mut Contexts, storages: &dyn Storages) -> Result {
    submit_mmc_details(contexts, storages)?;
    if let Ok((info, log)) = storages.take_mmc_error_info() {
        submit_errors(
            contexts,
            &info,
            &log,
            (CategoryId::NAND_ERROR_INFO, CategoryId::NAND_DRIVER_LOG),
            [
                FieldId::NAND_NUM_ACTIVATION_FAILURES,
                FieldId::NAND_NUM_ACTIVATION_ERROR_CORRECTIONS,
                FieldId::NAND_NUM_READ_WRITE_FAILURES,
                FieldId::NAND_NUM_READ_WRITE_ERROR_CORRECTIONS,
                FieldId::NAND_ERROR_LOG,
            ],
        )?;
    }
    submit_sd_card_details(contexts, storages)?;
    if let Ok((info, log)) = storages.take_sd_card_error_info() {
        submit_errors(
            contexts,
            &info,
            &log,
            (
                CategoryId::SD_CARD_ERROR_INFO,
                CategoryId::SD_CARD_DRIVER_LOG,
            ),
            [
                FieldId::SD_CARD_NUM_ACTIVATION_FAILURES,
                FieldId::SD_CARD_NUM_ACTIVATION_ERROR_CORRECTIONS,
                FieldId::SD_CARD_NUM_READ_WRITE_FAILURES,
                FieldId::SD_CARD_NUM_READ_WRITE_ERROR_CORRECTIONS,
                FieldId::SD_CARD_ERROR_LOG,
            ],
        )?;
    }
    submit_game_card_details(contexts, storages)?;
    submit_game_card_errors(contexts, storages)?;
    submit_file_system_errors(contexts, storages)?;
    submit_memory_report(contexts, storages)
}

fn submit_mmc_details(contexts: &mut Contexts, storages: &dyn Storages) -> Result {
    if let Ok(mut cid) = storages.mmc_cid() {
        clear_mmc_cid_serial_number(&mut cid);
        let mut record = ContextRecord::with_data_size(CategoryId::NAND_TYPE_INFO, MMC_CID_SIZE)?;
        record.add_bytes(FieldId::NAND_TYPE, &cid)?;
        contexts.submit(record)?;
    }

    let speed_mode = storages.mmc_speed_mode().map(|mode| match mode {
        MmcSpeedMode::IDENTIFICATION => "Identification",
        MmcSpeedMode::LEGACY_SPEED => "LegacySpeed",
        MmcSpeedMode::HIGH_SPEED => "HighSpeed",
        MmcSpeedMode::HS200 => "Hs200",
        MmcSpeedMode::HS400 => "Hs400",
        MmcSpeedMode::UNKNOWN => "Unknown",
        _ => "UnDefined",
    });
    submit_speed_mode(
        contexts,
        CategoryId::NAND_SPEED_MODE_INFO,
        FieldId::NAND_SPEED_MODE,
        speed_mode,
    )?;

    if let Ok(csd) = storages.mmc_extended_csd() {
        let mut record = ContextRecord::with_data_size(CategoryId::NAND_EXTENDED_CSD, 0)?;
        for (field, offset) in [
            (
                FieldId::NAND_PRE_EOL_INFO,
                MMC_EXTENDED_CSD_OFFSET_PRE_EOL_INFO,
            ),
            (
                FieldId::NAND_DEVICE_LIFE_TIME_EST_TYP_A,
                MMC_EXTENDED_CSD_OFFSET_DEVICE_LIFE_TIME_ESTIMATE_TYPE_A,
            ),
            (
                FieldId::NAND_DEVICE_LIFE_TIME_EST_TYP_B,
                MMC_EXTENDED_CSD_OFFSET_DEVICE_LIFE_TIME_ESTIMATE_TYPE_B,
            ),
        ] {
            record.add(field, u32::from(csd[offset]))?;
        }
        contexts.submit(record)?;
    }

    if let Ok(count) = storages.mmc_patrol_count() {
        let mut record = ContextRecord::with_data_size(CategoryId::NAND_PATROL_INFO, 0)?;
        record.add(FieldId::NAND_PATROL_COUNT, count)?;
        contexts.submit(record)?;
    }
    Ok(())
}

fn submit_sd_card_details(contexts: &mut Contexts, storages: &dyn Storages) -> Result {
    if let Ok(mut cid) = storages.sd_card_cid() {
        clear_sd_card_cid_serial_number(&mut cid);
        let category = CategoryId::MICRO_SD_TYPE_INFO;
        let mut record = ContextRecord::with_data_size(category, SD_CARD_CID_SIZE)?;
        record.add_bytes(FieldId::MICRO_SD_TYPE, &cid)?;
        contexts.submit(record)?;
    }

    let speed_mode = storages.sd_card_speed_mode().map(|mode| match mode {
        SdCardSpeedMode::IDENTIFICATION => "Identification",
        SdCardSpeedMode::DEFAULT_SPEED => "DefaultSpeed",
        SdCardSpeedMode::HIGH_SPEED => "HighSpeed",
        SdCardSpeedMode::SDR12 => "Sdr12",
        SdCardSpeedMode::SDR25 => "Sdr25",
        SdCardSpeedMode::SDR50 => "Sdr50",
        SdCardSpeedMode::SDR104 => "Sdr104",
        SdCardSpeedMode::DDR50 => "Ddr50",
        SdCardSpeedMode::UNKNOWN => "Unknown",
        _ => "UnDefined",
    });
    submit_speed_mode(
        contexts,
        CategoryId::MICRO_SD_SPEED_MODE_INFO,
        FieldId::MICRO_SD_SPEED_MODE,
        speed_mode,
    )?;

    let user = storages.sd_card_user_area_size();
    let protected = storages.sd_card_protected_area_size();
    if user.is_ok() || protected.is_ok() {
        let mut record = ContextRecord::with_data_size(CategoryId::SD_CARD_SIZE_SPEC, 0)?;
        if let Ok(size) = user {
            record.add(FieldId::SD_CARD_USER_AREA_SIZE, size)?;
        }
        if let Ok(size) = protected {
            record.add(FieldId::SD_CARD_PROTECTED_AREA_SIZE, size)?;
        }
        contexts.submit(record)?;
    }
    Ok(())
}

/// Submits the name of a speed mode, or the error if nobody knows the mode.
fn submit_speed_mode(
    contexts: &mut Contexts,
    category: CategoryId,
    field: FieldId,
    speed_mode: Result<&str>,
) -> Result {
    let mut record = ContextRecord::with_data_size(category, 0x20)?;
    match speed_mode {
        Ok(name) => record.add_string(field, name.as_bytes())?,
        Err(error) => {
            let mut text = [0; 0x20];
            // Ten characters always fit.
            let _ = write!(TextWriter::new(&mut text), "0x{:08X}", error.raw());
            record.add_string(field, until_zero(&text))?;
        }
    }
    contexts.submit(record)
}

/// Submits the errors of a storage and the log of its driver. The last field is for the log.
fn submit_errors(
    contexts: &mut Contexts,
    info: &StorageErrorInfo,
    log: &ErrorLog,
    (info_category, log_category): (CategoryId, CategoryId),
    [counts @ .., log_field]: [FieldId; 5],
) -> Result {
    let mut record = ContextRecord::with_data_size(info_category, 0)?;
    let values = [
        info.num_activation_failures,
        info.num_activation_error_corrections,
        info.num_read_write_failures,
        info.num_read_write_error_corrections,
    ];
    for (field, value) in counts.into_iter().zip(values) {
        record.add(field, value)?;
    }
    contexts.submit(record)?;

    let log = log.as_bytes();
    if !log.is_empty() {
        let mut record = ContextRecord::with_data_size(log_category, log.len())?;
        record.add_string(log_field, log)?;
        contexts.submit(record)?;
    }
    Ok(())
}

fn submit_game_card_details(contexts: &mut Contexts, storages: &dyn Storages) -> Result {
    const DATA_SIZE: usize = GAME_CARD_CID_SIZE + GAME_CARD_DEVICE_ID_SIZE;
    let mut record = ContextRecord::with_data_size(CategoryId::GAME_CARD_CID_INFO, DATA_SIZE)?;
    if storages.is_game_card_inserted()
        && let Ok(cid) = storages.game_card_cid()
    {
        record.add_bytes(FieldId::GAME_CARD_CID, &cid)?;
    }
    if storages.is_game_card_inserted()
        && let Ok(device_id) = storages.game_card_device_id()
    {
        record.add_bytes(FieldId::GAME_CARD_DEVICE_ID, &device_id)?;
    }
    contexts.submit(record)
}

// Upstream adds many of the small numbers below as `s32`, although the fields have other types.

fn submit_game_card_errors(contexts: &mut Contexts, storages: &dyn Storages) -> Result {
    let Ok(info) = storages.game_card_error_report_info() else {
        return Ok(());
    };
    let mut record = ContextRecord::with_data_size(CategoryId::GAME_CARD_ERROR_INFO, 0)?;
    for (field, count) in [
        (
            FieldId::GAME_CARD_CRC_ERROR_COUNT,
            info.game_card_crc_error_num,
        ),
        (
            FieldId::GAME_CARD_ASIC_CRC_ERROR_COUNT,
            info.asic_crc_error_num,
        ),
        (FieldId::GAME_CARD_REFRESH_COUNT, info.refresh_num),
        (
            FieldId::GAME_CARD_READ_RETRY_COUNT,
            info.retry_limit_out_num,
        ),
        (
            FieldId::GAME_CARD_TIMEOUT_RETRY_ERROR_COUNT,
            info.timeout_retry_num,
        ),
        (FieldId::GAME_CARD_INSERTION_COUNT, info.insertion_count),
        (FieldId::GAME_CARD_REMOVAL_COUNT, info.removal_count),
    ] {
        record.add(field, u32::from(count))?;
    }
    record.add(
        FieldId::GAME_CARD_ASIC_INITIALIZE_COUNT,
        info.initialize_count,
    )?;
    for (field, count) in [
        (
            FieldId::GAME_CARD_ASIC_REINITIALIZE_COUNT,
            info.asic_reinitialize_num,
        ),
        (
            FieldId::GAME_CARD_ASIC_REINITIALIZE_FAILURE_COUNT,
            info.asic_reinitialize_failure_num,
        ),
        (
            FieldId::GAME_CARD_ASIC_REINITIALIZE_FAILURE_DETAIL,
            info.asic_reinitialize_failure_detail,
        ),
        (
            FieldId::GAME_CARD_REFRESH_SUCCESS_COUNT,
            info.refresh_succeeded_count,
        ),
    ] {
        record.add(field, i32::from(count))?;
    }
    record.add(FieldId::GAME_CARD_AWAKEN_COUNT, info.awaken_count)?;
    let failures = i32::from(info.awaken_failure_num);
    record.add(FieldId::GAME_CARD_AWAKEN_FAILURE_COUNT, failures)?;
    for (field, value) in [
        (
            FieldId::GAME_CARD_READ_COUNT_FROM_INSERT,
            info.read_count_from_insert,
        ),
        (
            FieldId::GAME_CARD_READ_COUNT_FROM_AWAKEN,
            info.read_count_from_awaken,
        ),
        (
            FieldId::GAME_CARD_LAST_READ_ERROR_PAGE_ADDRESS,
            info.last_read_error_page_address,
        ),
        (
            FieldId::GAME_CARD_LAST_READ_ERROR_PAGE_COUNT,
            info.last_read_error_page_count,
        ),
        (
            FieldId::GAME_CARD_LAST_DEACTIVATE_REASON_RESULT,
            info.last_deactivate_reason_result,
        ),
    ] {
        record.add(field, value)?;
    }
    let reason = i32::from(info.last_deactivate_reason);
    record.add(FieldId::GAME_CARD_LAST_DEACTIVATE_REASON, reason)?;
    contexts.submit(record)
}

fn submit_file_system_errors(contexts: &mut Contexts, storages: &dyn Storages) -> Result {
    let Ok(info) = storages.take_file_system_proxy_error_info() else {
        return Ok(());
    };
    let category = CategoryId::FS_PROXY_ERROR_INFO;
    let mut record = ContextRecord::with_data_size(category, FatError::NAME_MAX_LENGTH)?;
    record.add(
        FieldId::FS_REMOUNT_FOR_DATA_CORRUPT_COUNT,
        info.rom_fs_remount_for_data_corruption_count,
    )?;
    record.add(
        FieldId::FS_REMOUNT_FOR_DATA_CORRUPT_RETRY_OUT_COUNT,
        info.rom_fs_unrecoverable_data_corruption_by_remount_count,
    )?;
    record.add(FieldId::FAT_FS_ERROR, info.fat_fs_error.error)?;
    record.add(FieldId::FAT_FS_EXTRA_ERROR, info.fat_fs_error.extra_error)?;
    record.add(FieldId::FAT_FS_ERROR_DRIVE, info.fat_fs_error.drive_id)?;
    record.add_string(FieldId::FAT_FS_ERROR_NAME, &info.fat_fs_error.name)?;
    record.add(
        FieldId::FS_RECOVERED_BY_INVALIDATE_CACHE_COUNT,
        info.rom_fs_recovered_by_invalidate_cache_count,
    )?;
    record.add(
        FieldId::FS_SAVE_DATA_INDEX_COUNT,
        info.save_data_index_count,
    )?;

    let (system, user) = (
        info.bis_system_fat_report_info_1,
        info.bis_user_fat_report_info_1,
    );
    let sd_card = info.sd_card_fat_report_info_1;
    for (field, count) in [
        (
            FieldId::FAT_FS_BIS_SYSTEM_FILE_PEAK_OPEN_COUNT,
            system.open_file_peak_count,
        ),
        (
            FieldId::FAT_FS_BIS_SYSTEM_DIRECTORY_PEAK_OPEN_COUNT,
            system.open_directory_peak_count,
        ),
        (
            FieldId::FAT_FS_BIS_USER_FILE_PEAK_OPEN_COUNT,
            user.open_file_peak_count,
        ),
        (
            FieldId::FAT_FS_BIS_USER_DIRECTORY_PEAK_OPEN_COUNT,
            user.open_directory_peak_count,
        ),
        (
            FieldId::FAT_FS_SD_CARD_FILE_PEAK_OPEN_COUNT,
            sd_card.open_file_peak_count,
        ),
        (
            FieldId::FAT_FS_SD_CARD_DIRECTORY_PEAK_OPEN_COUNT,
            sd_card.open_directory_peak_count,
        ),
    ] {
        record.add(field, i32::from(count))?;
    }
    let (system, user) = (
        info.bis_system_fat_report_info_2,
        info.bis_user_fat_report_info_2,
    );
    let sd_card = info.sd_card_fat_report_info_2;
    for (field, count) in [
        (
            FieldId::FAT_FS_BIS_SYSTEM_UNIQUE_FILE_ENTRY_PEAK_OPEN_COUNT,
            system.open_unique_file_entry_peak_count,
        ),
        (
            FieldId::FAT_FS_BIS_SYSTEM_UNIQUE_DIRECTORY_ENTRY_PEAK_OPEN_COUNT,
            system.open_unique_directory_entry_peak_count,
        ),
        (
            FieldId::FAT_FS_BIS_USER_UNIQUE_FILE_ENTRY_PEAK_OPEN_COUNT,
            user.open_unique_file_entry_peak_count,
        ),
        (
            FieldId::FAT_FS_BIS_USER_UNIQUE_DIRECTORY_ENTRY_PEAK_OPEN_COUNT,
            user.open_unique_directory_entry_peak_count,
        ),
        (
            FieldId::FAT_FS_SD_CARD_UNIQUE_FILE_ENTRY_PEAK_OPEN_COUNT,
            sd_card.open_unique_file_entry_peak_count,
        ),
        (
            FieldId::FAT_FS_SD_CARD_UNIQUE_DIRECTORY_ENTRY_PEAK_OPEN_COUNT,
            sd_card.open_unique_directory_entry_peak_count,
        ),
    ] {
        record.add(field, i32::from(count))?;
    }
    contexts.submit(record)?;

    let mut record = ContextRecord::with_data_size(CategoryId::FS_PROXY_ERROR_INFO2, 0)?;
    record.add(
        FieldId::FS_DEEP_RETRY_START_COUNT,
        info.rom_fs_deep_retry_start_count,
    )?;
    record.add(
        FieldId::FS_UNRECOVERABLE_BY_GAME_CARD_ACCESS_FAILED_COUNT,
        info.rom_fs_unrecoverable_by_game_card_access_failed_count,
    )?;
    for (info, [result, error, safe_error]) in [
        (
            info.bis_system_fat_safe_info,
            [
                FieldId::FAT_FS_BIS_SYSTEM_FAT_SAFE_CONTROL_RESULT,
                FieldId::FAT_FS_BIS_SYSTEM_FAT_ERROR_NUMBER,
                FieldId::FAT_FS_BIS_SYSTEM_FAT_SAFE_ERROR_NUMBER,
            ],
        ),
        (
            info.bis_user_fat_safe_info,
            [
                FieldId::FAT_FS_BIS_USER_FAT_SAFE_CONTROL_RESULT,
                FieldId::FAT_FS_BIS_USER_FAT_ERROR_NUMBER,
                FieldId::FAT_FS_BIS_USER_FAT_SAFE_ERROR_NUMBER,
            ],
        ),
    ] {
        record.add(result, i32::from(info.result as u8))?;
        record.add(error, info.error_number)?;
        record.add(safe_error, info.safe_error_number)?;
    }
    contexts.submit(record)
}

fn submit_memory_report(contexts: &mut Contexts, storages: &dyn Storages) -> Result {
    let Ok(info) = storages.take_memory_report_info() else {
        return Ok(());
    };
    let mut record = ContextRecord::with_data_size(CategoryId::FS_MEMORY_INFO, 0)?;
    for (field, value) in [
        (
            FieldId::FS_POOLED_BUFFER_PEAK_FREE_SIZE,
            info.pooled_buffer_peak_free_size,
        ),
        (
            FieldId::FS_POOLED_BUFFER_RETRIED_COUNT,
            info.pooled_buffer_retried_count,
        ),
        (
            FieldId::FS_POOLED_BUFFER_REDUCE_ALLOCATION_COUNT,
            info.pooled_buffer_reduce_allocation_count,
        ),
        (
            FieldId::FS_BUFFER_MANAGER_PEAK_FREE_SIZE,
            info.buffer_manager_peak_free_size,
        ),
        (
            FieldId::FS_BUFFER_MANAGER_RETRIED_COUNT,
            info.buffer_manager_retried_count,
        ),
        (
            FieldId::FS_EXP_HEAP_PEAK_FREE_SIZE,
            info.exp_heap_peak_free_size,
        ),
        (
            FieldId::FS_BUFFER_POOL_PEAK_FREE_SIZE,
            info.buffer_pool_peak_free_size,
        ),
        (
            FieldId::FS_PATROL_READ_ALLOCATE_BUFFER_SUCCESS_COUNT,
            info.patrol_read_allocate_buffer_success_count,
        ),
        (
            FieldId::FS_PATROL_READ_ALLOCATE_BUFFER_FAILURE_COUNT,
            info.patrol_read_allocate_buffer_failure_count,
        ),
        (
            FieldId::FS_BUFFER_MANAGER_PEAK_TOTAL_ALLOCATABLE_SIZE,
            info.buffer_manager_peak_total_allocatable_size,
        ),
        (
            FieldId::FS_BUFFER_POOL_MAX_ALLOCATE_SIZE,
            info.buffer_pool_max_allocate_size,
        ),
        (
            FieldId::FS_POOLED_BUFFER_FAILED_IDEAL_ALLOCATION_COUNT_ON_ASYNC_ACCESS,
            info.pooled_buffer_failed_ideal_allocation_count_on_async_access,
        ),
    ] {
        record.add(field, value)?;
    }
    contexts.submit(record)
}
