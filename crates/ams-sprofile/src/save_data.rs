// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;

use ams_fs::{FileSystem, SaveDataAttribute, SaveDataFlags, SaveDataSpaceId, SaveDataType, UserId};
use ams_fs_client::{
    RemoteFileSystem, create_system_save_data, delete_system_save_data, file_system_proxy,
};
use ams_ncm_types::ProgramId;
use ams_results::{Result, fs, svc};
use ams_util::KIB;

/// The save data with the profiles.
pub trait SaveData: Send + Sync {
    /// Creates the save data if there is none.
    #[doc(alias = "CreateSaveData")]
    fn create(&self) -> Result;
    fn open(&self) -> Result<Box<dyn FileSystem>>;
    /// Deletes the save data. Nothing uses it any more.
    fn delete(&self) -> Result;
}

const ID: u64 = 0x8000_0000_0000_0220;
const SIZE: i64 = 0x1C0000;
const JOURNAL_SIZE: i64 = 512 * KIB as i64;
const FLAGS: SaveDataFlags = SaveDataFlags::KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA;

/// The save data of the console.
#[derive(Clone, Copy, Debug, Default)]
#[doc(alias = "SaveDataInfo")]
pub struct SystemSaveData;

impl SaveData for SystemSaveData {
    fn create(&self) -> Result {
        let space_id = SaveDataSpaceId::SYSTEM;
        let user_id = UserId::INVALID;
        match create_system_save_data(space_id, ID, user_id, 0, SIZE, JOURNAL_SIZE, FLAGS) {
            Err(error) if error.code() == fs::PATH_ALREADY_EXISTS => Ok(()),
            result => result,
        }
    }

    fn open(&self) -> Result<Box<dyn FileSystem>> {
        let attribute = SaveDataAttribute::new(
            ProgramId::INVALID,
            SaveDataType::SYSTEM,
            UserId::INVALID,
            ID,
        );
        let file_system = file_system_proxy().open_save_data_file_system_by_system_save_data_id(
            SaveDataSpaceId::SYSTEM,
            attribute,
        )?;
        Ok(Box::new(RemoteFileSystem::from(
            file_system.ok_or(svc::INVALID_HANDLE)?,
        )))
    }

    fn delete(&self) -> Result {
        delete_system_save_data(SaveDataSpaceId::SYSTEM, ID, UserId::INVALID)
    }
}
