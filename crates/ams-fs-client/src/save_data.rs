// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Save data of the system, of applications and of the console.

use core::fmt::{self, Write};

use ams_fs::{
    INVALID_SYSTEM_SAVE_DATA_ID, SaveDataAttribute, SaveDataCreationInfo, SaveDataExtraData,
    SaveDataFlags, SaveDataId, SaveDataSpaceId, SaveDataType, UserId,
};
use ams_ncm_types::{ApplicationId, ProgramId};
use ams_os::{expect_success, target_firmware};
use ams_results::{Result, fs};
use ams_sf::TargetFirmware;
use bytemuck::Zeroable;

use crate::access_log::{self, Call, IdName, Target, Text};
use crate::context::check;
use crate::file_system_proxy;
use crate::mount_name::check_mount_name;
use crate::mount_table::{mount, register_remote};

fn attribute_of_system(user_id: UserId, id: SaveDataId) -> SaveDataAttribute {
    SaveDataAttribute::new(ProgramId::INVALID, SaveDataType::SYSTEM, user_id, id)
}

fn log_user(text: &mut Text, user_id: UserId) -> fmt::Result {
    let [first, second] = user_id.0;
    write!(text, ", userid: 0x{first:016x}{second:016x}")
}

fn log_save_data(text: &mut Text, space_id: SaveDataSpaceId, id: SaveDataId) -> fmt::Result {
    let space_id = IdName::from(space_id);
    write!(text, ", savedataspaceid: {space_id}, savedataid: {id:#x}")
}

/// Calls a function that needs no mounted file system.
fn call(
    function: &'static str,
    operation: impl FnOnce() -> Result,
    details: impl FnOnce(&mut Text) -> fmt::Result,
) -> Result {
    let call = Call::new(function, access_log::is_enabled(Target::SYSTEM));
    check(call.run(operation, |text, _| details(text)))
}

/// Mounts save data of a system module. Most have [`SaveDataSpaceId::SYSTEM`] and
/// [`UserId::INVALID`].
pub fn mount_system_save_data(
    name: &str,
    space_id: SaveDataSpaceId,
    id: SaveDataId,
    user_id: UserId,
) -> Result {
    mount(
        "MountSystemSaveData",
        Target::SYSTEM,
        name,
        || {
            check_mount_name(name)?;
            let attribute = attribute_of_system(user_id, id);
            let file_system = file_system_proxy()
                .open_save_data_file_system_by_system_save_data_id(space_id, attribute)?;
            let error = fs::ALLOCATION_MEMORY_FAILED_IN_SYSTEM_SAVE_DATA_A;
            register_remote(name, file_system, error, None)
        },
        |text| {
            log_save_data(text, space_id, id)?;
            log_user(text, user_id)
        },
    )
}

fn mount_device_save_data_with(name: &str, program_id: ProgramId) -> Result {
    check_mount_name(name)?;
    let attribute = SaveDataAttribute::new(
        program_id,
        SaveDataType::DEVICE,
        UserId::INVALID,
        INVALID_SYSTEM_SAVE_DATA_ID,
    );
    let file_system =
        file_system_proxy().open_save_data_file_system(SaveDataSpaceId::USER, attribute)?;
    let error = fs::ALLOCATION_MEMORY_FAILED_IN_DEVICE_SAVE_DATA_A;
    register_remote(name, file_system, error, None)
}

/// Mounts the save data that all users of the console share.
pub fn mount_device_save_data(name: &str) -> Result {
    mount(
        "MountDeviceSaveData",
        Target::APPLICATION,
        name,
        || mount_device_save_data_with(name, ProgramId::INVALID),
        |_| Ok(()),
    )
}

/// Mounts the save data that all users of the console share, of another application.
#[doc(alias = "MountDeviceSaveData")]
pub fn mount_device_save_data_of_application(name: &str, id: ApplicationId) -> Result {
    mount(
        "MountDeviceSaveData",
        Target::APPLICATION,
        name,
        || mount_device_save_data_with(name, id.into()),
        |text| write!(text, ", applicationid: {:#x}", id.0),
    )
}

/// Reads what the system knows about save data.
#[doc(alias = "ReadSaveDataFileSystemExtraData")]
pub fn read_save_data_extra_data(id: SaveDataId) -> Result<SaveDataExtraData> {
    let mut data = SaveDataExtraData::zeroed();
    let buffer = bytemuck::bytes_of_mut(&mut data);
    check(file_system_proxy().read_save_data_file_system_extra_data(buffer, id))?;
    Ok(data)
}

/// Reads what the system knows about save data in one place.
#[doc(alias = "ReadSaveDataFileSystemExtraData")]
pub fn read_save_data_extra_data_in_space(
    space_id: SaveDataSpaceId,
    id: SaveDataId,
) -> Result<SaveDataExtraData> {
    let mut data = SaveDataExtraData::zeroed();
    let buffer = bytemuck::bytes_of_mut(&mut data);
    let proxy = file_system_proxy();
    check(proxy.read_save_data_file_system_extra_data_by_save_data_space_id(buffer, space_id, id))?;
    Ok(data)
}

/// Changes what the system knows about save data. The service only takes some of the fields.
#[doc(alias = "WriteSaveDataFileSystemExtraData")]
pub fn write_save_data_extra_data(
    space_id: SaveDataSpaceId,
    id: SaveDataId,
    data: &SaveDataExtraData,
) -> Result {
    let buffer = bytemuck::bytes_of(data);
    check(file_system_proxy().write_save_data_file_system_extra_data(id, space_id, buffer))
}

/// Lets functions fail when save data are not there, instead of creating them.
///
/// Does nothing since 22.0.0. Ends the program if the service does not allow it.
pub fn disable_auto_save_data_creation() {
    if target_firmware() < TargetFirmware::V22_0_0 {
        expect_success(file_system_proxy().disable_auto_save_data_creation());
    }
}

/// Creates save data of a system module.
///
/// Most have [`SaveDataSpaceId::SYSTEM`], [`UserId::INVALID`] and the owner zero.
pub fn create_system_save_data(
    space_id: SaveDataSpaceId,
    id: SaveDataId,
    user_id: UserId,
    owner_id: u64,
    size: i64,
    journal_size: i64,
    flags: SaveDataFlags,
) -> Result {
    call(
        "CreateSystemSaveData",
        || {
            let info = SaveDataCreationInfo::new(size, journal_size, owner_id, flags, space_id);
            let attribute = attribute_of_system(user_id, id);
            file_system_proxy().create_save_data_file_system_by_system_save_data_id(attribute, info)
        },
        |text| {
            log_save_data(text, space_id, id)?;
            log_user(text, user_id)?;
            write!(
                text,
                ", save_data_owner_id: {owner_id:#x}, save_data_size: {size}"
            )?;
            write!(text, ", save_data_journal_size: {journal_size}")?;
            write!(text, ", save_data_flags: 0x{:08X}", flags.bits())
        },
    )
}

pub fn delete_save_data(id: SaveDataId) -> Result {
    call(
        "DeleteSaveData",
        || file_system_proxy().delete_save_data_file_system(id),
        |text| write!(text, ", savedataid: {id:#x}"),
    )
}

#[doc(alias = "DeleteSaveData")]
pub fn delete_save_data_in_space(space_id: SaveDataSpaceId, id: SaveDataId) -> Result {
    call(
        "DeleteSaveData",
        || file_system_proxy().delete_save_data_file_system_by_save_data_space_id(space_id, id),
        |text| log_save_data(text, space_id, id),
    )
}

pub fn delete_system_save_data(
    space_id: SaveDataSpaceId,
    id: SaveDataId,
    user_id: UserId,
) -> Result {
    call(
        "DeleteSystemSaveData",
        || {
            let attribute = attribute_of_system(user_id, id);
            file_system_proxy()
                .delete_save_data_file_system_by_save_data_attribute(space_id, attribute)
        },
        |text| {
            log_save_data(text, space_id, id)?;
            log_user(text, user_id)
        },
    )
}

#[doc(alias = "GetSaveDataFlags")]
pub fn save_data_flags(id: SaveDataId) -> Result<SaveDataFlags> {
    Ok(read_save_data_extra_data(id)?.flags)
}

#[doc(alias = "GetSaveDataFlags")]
pub fn save_data_flags_in_space(
    space_id: SaveDataSpaceId,
    id: SaveDataId,
) -> Result<SaveDataFlags> {
    Ok(read_save_data_extra_data_in_space(space_id, id)?.flags)
}

pub fn set_save_data_flags(
    id: SaveDataId,
    space_id: SaveDataSpaceId,
    flags: SaveDataFlags,
) -> Result {
    let mut data = read_save_data_extra_data_in_space(space_id, id)?;
    data.flags = flags;
    write_save_data_extra_data(space_id, id, &data)
}

#[doc(alias = "GetSaveDataAvailableSize")]
pub fn save_data_available_size(id: SaveDataId) -> Result<i64> {
    Ok(read_save_data_extra_data(id)?.available_size)
}

#[doc(alias = "GetSaveDataJournalSize")]
pub fn save_data_journal_size(id: SaveDataId) -> Result<i64> {
    Ok(read_save_data_extra_data(id)?.journal_size)
}

/// Makes room for more data.
pub fn extend_save_data(
    space_id: SaveDataSpaceId,
    id: SaveDataId,
    available_size: i64,
    journal_size: i64,
) -> Result {
    call(
        "ExtendSaveData",
        || {
            file_system_proxy().extend_save_data_file_system(
                space_id,
                id,
                available_size,
                journal_size,
            )
        },
        |text| {
            log_save_data(text, space_id, id)?;
            write!(text, ", save_data_size: {available_size}")?;
            write!(text, ", save_data_journal_size: {journal_size}")
        },
    )
}
