// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The store of the settings for developers.
//!
//! Every setting has the name of a group, a key, and bytes as its value. The defaults come from two
//! system data, one for all consoles and one for the model. What differs from them is in a system
//! save data, which only counts on consoles for development.
//!
//! [`KeyValueStore`] reads all of them when something needs a value for the first time, and works in
//! a `static`. It does not write a change at once, so a thread has to call
//! [`write_back`](KeyValueStore::write_back) again and again.
//!
//! Each file starts with its size in 32 bits. The entries follow without space in between: the size
//! of the name, the name, the type in 8 bits, the size of the value, and the value. The name is the
//! one of the group and the key with `!` in between, and ends with a zero.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod data;
mod map;
mod save_data;
mod store;

use alloc::sync::Arc;

use ams_fs::{FileSystem, SaveDataFlags, SaveDataId, SaveDataSpaceId};
use ams_ncm_types::{SystemDataId, SystemProgramId};
use ams_results::Result;
use ams_smc::HardwareType;

pub use map::Item;
pub use save_data::{SystemSaveData, SystemSaveDataInfo};
pub use store::{KeyIterator, KeyValueStore};

/// What the store needs from the console.
pub trait Console {
    #[doc(alias = "GetSplHardwareType")]
    fn hardware_type(&self) -> HardwareType;

    #[doc(alias = "IsSplDevelopment")]
    fn is_development(&self) -> bool;

    #[doc(alias = "fs::MountSystemData")]
    fn open_system_data(&self, id: SystemDataId) -> Result<Arc<dyn FileSystem>>;

    #[doc(alias = "fs::MountSystemSaveData")]
    fn open_system_save_data(
        &self,
        space_id: SaveDataSpaceId,
        id: SaveDataId,
    ) -> Result<Arc<dyn FileSystem>>;

    /// Creates a save data for `owner`.
    #[doc(alias = "fs::CreateSystemSaveData")]
    fn create_system_save_data(&self, owner: SystemProgramId, info: &SystemSaveDataInfo) -> Result;

    #[doc(alias = "fs::GetSaveDataFlags")]
    fn save_data_flags(&self, space_id: SaveDataSpaceId, id: SaveDataId) -> Result<SaveDataFlags>;

    #[doc(alias = "fs::SetSaveDataFlags")]
    fn set_save_data_flags(
        &self,
        space_id: SaveDataSpaceId,
        id: SaveDataId,
        flags: SaveDataFlags,
    ) -> Result;

    /// From now on, opening a save data that is not there gives an error.
    #[doc(alias = "fs::DisableAutoSaveDataCreation")]
    fn disable_auto_save_data_creation(&self);
}
