// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The built-in storage, the SD card and game cards.

use core::fmt::{self, Write};

use ams_fs::{
    BisPartitionId, GAME_CARD_CID_SIZE, GameCardErrorReportInfo, GameCardHandle, GameCardPartition,
    MmcSpeedMode, SdCardSpeedMode, StorageErrorInfo, try_box,
};
use ams_fssrv_sf::{DeviceOperatorClient, Path as EncodedPath};
use ams_os::expect_success;
use ams_results::{Result, fs};

use crate::access_log::{self, Call, IdName, Target};
use crate::context::check;
use crate::mount_name::{
    BIS_CALIBRATION_FILE_PARTITION_MOUNT_NAME, BIS_SAFE_MODE_PARTITION_MOUNT_NAME,
    BIS_SYSTEM_PARTITION_MOUNT_NAME, BIS_USER_PARTITION_MOUNT_NAME, FixedName,
    GAME_CARD_FILE_SYSTEM_MOUNT_NAME, SD_CARD_FILE_SYSTEM_MOUNT_NAME, check_allowing_reserved,
};
use crate::mount_table::{mount, register_remote};
use crate::remote::{count_within, object};
use crate::{
    RemoteEventNotifier, RemoteFileSystem, RemoteStorage, ServiceObject, file_system_proxy,
    register,
};

/// Returns the usual name of a partition of the built-in storage.
///
/// # Panics
///
/// Panics if the partition has no file system.
#[doc(alias = "GetBisMountName")]
pub fn bis_mount_name(id: BisPartitionId) -> &'static str {
    match id {
        BisPartitionId::CALIBRATION_FILE => BIS_CALIBRATION_FILE_PARTITION_MOUNT_NAME,
        BisPartitionId::SAFE_MODE => BIS_SAFE_MODE_PARTITION_MOUNT_NAME,
        BisPartitionId::USER => BIS_USER_PARTITION_MOUNT_NAME,
        BisPartitionId::SYSTEM => BIS_SYSTEM_PARTITION_MOUNT_NAME,
        _ => panic!("{id:?} has no file system"),
    }
}

/// Mounts a partition of the built-in storage, for example with the name from [`bis_mount_name`].
///
/// # Panics
///
/// Panics if the partition has no file system.
pub fn mount_bis(name: &str, id: BisPartitionId) -> Result {
    mount(
        "MountBis",
        Target::SYSTEM,
        name,
        || {
            check_allowing_reserved(name)?;
            // Upstream does not send its path for the root either.
            let root = EncodedPath::default();
            let file_system = file_system_proxy().open_bis_file_system(&root, id)?;
            let common_name = FixedName(bis_mount_name(id));
            let common_name = try_box(common_name, fs::ALLOCATION_MEMORY_FAILED_IN_BIS_A)?;
            let error = fs::ALLOCATION_MEMORY_FAILED_IN_BIS_B;
            register_remote(name, file_system, error, Some(common_name))
        },
        |text| {
            let id = IdName::from(id);
            write!(text, ", bispartitionid: {id}, path: \"(null)\"")
        },
    )
}

/// Opens a partition of the built-in storage without its file system.
pub fn open_bis_partition(id: BisPartitionId) -> Result<RemoteStorage<ServiceObject>> {
    let storage = check(file_system_proxy().open_bis_storage(id).and_then(object))?;
    Ok(storage.into())
}

/// Ends the program if the service does not allow it.
pub fn invalidate_bis_cache() {
    expect_success(file_system_proxy().invalidate_bis_cache());
}

fn device_operator() -> Result<DeviceOperatorClient<ServiceObject>> {
    check(file_system_proxy().open_device_operator().and_then(object))
}

/// Asks the service for something about a device.
fn ask<T>(question: impl FnOnce(&DeviceOperatorClient<ServiceObject>) -> Result<T>) -> Result<T> {
    let device_operator = device_operator()?;
    check(question(&device_operator))
}

/// Common paths of game cards have the handle, which is another one for every inserted card.
struct GameCardName {
    handle: GameCardHandle,
    partition: GameCardPartition,
}

impl fmt::Display for GameCardName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let suffix = match self.partition {
            GameCardPartition::UPDATE => 'U',
            GameCardPartition::NORMAL => 'N',
            GameCardPartition::SECURE => 'S',
            partition => panic!("{partition:?} has no common name"),
        };
        let handle = self.handle.0;
        write!(f, "{GAME_CARD_FILE_SYSTEM_MOUNT_NAME}{suffix}{handle:08x}:")
    }
}

/// Returns the handle of the inserted game card.
#[doc(alias = "GetGameCardHandle")]
pub fn game_card_handle() -> Result<GameCardHandle> {
    ask(|device| device.game_card_handle())
}

pub fn mount_game_card_partition(
    name: &str,
    handle: GameCardHandle,
    partition: GameCardPartition,
) -> Result {
    mount(
        "MountGameCardPartition",
        Target::SYSTEM,
        name,
        || {
            check_allowing_reserved(name)?;
            let file_system = file_system_proxy().open_game_card_file_system(handle, partition)?;
            let common_name = GameCardName { handle, partition };
            let common_name = try_box(common_name, fs::ALLOCATION_MEMORY_FAILED_IN_GAME_CARD_D)?;
            let error = fs::ALLOCATION_MEMORY_FAILED_IN_GAME_CARD_C;
            register_remote(name, file_system, error, Some(common_name))
        },
        |text| {
            let (handle, partition) = (handle.0, IdName::from(partition));
            write!(
                text,
                ", gamecard_handle: 0x{handle:X}, gamecard_partition: {partition}"
            )
        },
    )
}

/// Ends the program if the service does not answer.
pub fn is_game_card_inserted() -> bool {
    expect_success(ask(|device| device.is_game_card_inserted()))
}

/// Returns what identifies the type of the inserted game card.
#[doc(alias = "GetGameCardCid")]
pub fn game_card_cid() -> Result<[u8; GAME_CARD_CID_SIZE]> {
    let mut cid = [0; GAME_CARD_CID_SIZE];
    ask(|device| device.game_card_id_set(&mut cid, GAME_CARD_CID_SIZE as i64))?;
    Ok(cid)
}

/// Fills `id` with the ID of the inserted game card, which needs
/// [`GAME_CARD_DEVICE_ID_SIZE`](ams_fs::GAME_CARD_DEVICE_ID_SIZE) bytes.
#[doc(alias = "GetGameCardDeviceId")]
pub fn game_card_device_id(id: &mut [u8]) -> Result {
    let size = id.len() as i64;
    ask(|device| device.game_card_device_id(id, size))
}

#[doc(alias = "GetGameCardErrorReportInfo")]
pub fn game_card_error_report_info() -> Result<GameCardErrorReportInfo> {
    ask(|device| device.game_card_error_report_info())
}

/// Opens the SD card like [`mount_sd_card`].
#[doc(alias = "OpenSdCardFileSystem")]
pub fn open_sd_card() -> Result<RemoteFileSystem<ServiceObject>> {
    let file_system = file_system_proxy().open_sd_card_file_system()?;
    Ok(object(file_system)?.into())
}

/// Mounts the SD card.
///
/// Unlike all others, this function never ends the program because of an error of the service.
pub fn mount_sd_card(name: &str) -> Result {
    let call = Call::new("MountSdCard", access_log::is_enabled(Target::APPLICATION));
    check(call.run_and_log_error(
        || check_allowing_reserved(name),
        |text| text.quoted("name", name.as_bytes()),
    ))?;

    let error = fs::ALLOCATION_MEMORY_FAILED_IN_SD_CARD_A;
    let file_system = try_box(open_sd_card()?, error)?;
    let common_name = try_box(FixedName(SD_CARD_FILE_SYSTEM_MOUNT_NAME), error)?;
    register(name, file_system, Some(common_name))
}

/// Returns an event that is signaled when a card is inserted or removed.
pub fn open_sd_card_detection_event_notifier() -> Result<RemoteEventNotifier<ServiceObject>> {
    let notifier = file_system_proxy().open_sd_card_detection_event_notifier();
    Ok(check(notifier.and_then(object))?.into())
}

/// Ends the program if the service does not answer.
pub fn is_sd_card_inserted() -> bool {
    expect_success(ask(|device| device.is_sd_card_inserted()))
}

#[doc(alias = "GetSdCardSpeedMode")]
pub fn sd_card_speed_mode() -> Result<SdCardSpeedMode> {
    let mode = ask(|device| device.sd_card_speed_mode())?;
    Ok(SdCardSpeedMode(mode as u32))
}

/// Fills `cid` with what identifies the SD card, which needs
/// [`SD_CARD_CID_SIZE`](ams_fs::SD_CARD_CID_SIZE) bytes.
#[doc(alias = "GetSdCardCid")]
pub fn sd_card_cid(cid: &mut [u8]) -> Result {
    let size = cid.len() as i64;
    ask(|device| device.sd_card_cid(cid, size))
}

#[doc(alias = "GetSdCardUserAreaSize")]
pub fn sd_card_user_area_size() -> Result<i64> {
    ask(|device| device.sd_card_user_area_size())
}

#[doc(alias = "GetSdCardProtectedAreaSize")]
pub fn sd_card_protected_area_size() -> Result<i64> {
    ask(|device| device.sd_card_protected_area_size())
}

/// Returns the errors of the SD card since the last call and the length of the text in `log`.
pub fn get_and_clear_sd_card_error_info(log: &mut [u8]) -> Result<(StorageErrorInfo, usize)> {
    let size = log.len();
    let (info, count) = ask(|device| device.get_and_clear_sd_card_error_info(log, size as i64))?;
    Ok((info, count_within(count, size)))
}

/// Fills `cid` with what identifies the built-in storage, which needs
/// [`MMC_CID_SIZE`](ams_fs::MMC_CID_SIZE) bytes.
#[doc(alias = "GetMmcCid")]
pub fn mmc_cid(cid: &mut [u8]) -> Result {
    let size = cid.len() as i64;
    ask(|device| device.mmc_cid(cid, size))
}

#[doc(alias = "GetMmcSpeedMode")]
pub fn mmc_speed_mode() -> Result<MmcSpeedMode> {
    let mode = ask(|device| device.mmc_speed_mode())?;
    Ok(MmcSpeedMode(mode as u32))
}

/// Returns how often the service has read the whole built-in storage to refresh it.
#[doc(alias = "GetMmcPatrolCount")]
pub fn mmc_patrol_count() -> Result<u32> {
    ask(|device| device.mmc_patrol_count())
}

/// Returns the errors of the built-in storage since the last call and the length of the text in
/// `log`.
pub fn get_and_clear_mmc_error_info(log: &mut [u8]) -> Result<(StorageErrorInfo, usize)> {
    let size = log.len();
    let (info, count) = ask(|device| device.get_and_clear_mmc_error_info(log, size as i64))?;
    Ok((info, count_within(count, size)))
}

/// Fills `csd` with a register of the built-in storage, which needs
/// [`MMC_EXTENDED_CSD_SIZE`](ams_fs::MMC_EXTENDED_CSD_SIZE) bytes.
#[doc(alias = "GetMmcExtendedCsd")]
pub fn mmc_extended_csd(csd: &mut [u8]) -> Result {
    let size = csd.len() as i64;
    ask(|device| device.mmc_extended_csd(csd, size))
}
