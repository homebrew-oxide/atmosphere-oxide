// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Installed data, which are RomFS images.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::Write;

use ams_fs::{RomFsFileSystem, Storage, try_arc, try_box};
use ams_ncm_types::{DataId, StorageId, SystemDataId};
use ams_results::{Result, fs};

use crate::access_log::{self, Call, Target, number_or_zero};
use crate::context::check;
use crate::mount_name::check_mount_name;
use crate::mount_table::mount;
use crate::{open_data_storage, register};

/// Returns how much memory [`mount_data_with_cache`] needs, which is at least 32 bytes.
pub fn query_mount_data_cache_size(data_id: DataId, storage_id: StorageId) -> Result<usize> {
    const MINIMUM: usize = 32;
    let storage = open_data_storage(data_id, storage_id)?;
    Ok(check(RomFsFileSystem::cache_size(&storage))?.max(MINIMUM))
}

fn mount_data_as(
    name: &str,
    data_id: DataId,
    storage_id: StorageId,
    open: impl FnOnce(Arc<dyn Storage>) -> Result<RomFsFileSystem>,
) -> Result {
    check(check_mount_name(name))?;
    let storage = open_data_storage(data_id, storage_id)?;
    let storage = try_arc(storage, fs::ALLOCATION_MEMORY_FAILED_IN_DATA_A)?;
    let file_system = try_box(open(storage)?, fs::ALLOCATION_MEMORY_FAILED_IN_DATA_B)?;
    register(name, file_system, None)
}

/// Mounts installed data. Every access reads the tables of the image again.
pub fn mount_data(name: &str, data_id: DataId, storage_id: StorageId) -> Result {
    mount_data_as(name, data_id, storage_id, RomFsFileSystem::new)
}

/// Mounts installed data and keeps the tables of the image in `cache`.
/// [`query_mount_data_cache_size`] tells how large it has to be.
#[doc(alias = "MountData")]
pub fn mount_data_with_cache(
    name: &str,
    data_id: DataId,
    storage_id: StorageId,
    cache: Vec<u8>,
) -> Result {
    mount_data_as(name, data_id, storage_id, |storage| {
        RomFsFileSystem::with_cache(storage, cache)
    })
}

/// Returns how much memory [`mount_system_data_with_cache`] needs.
pub fn query_mount_system_data_cache_size(data_id: SystemDataId) -> Result<usize> {
    let call = Call::new(
        "QueryMountSystemDataCacheSize",
        access_log::is_enabled(Target::SYSTEM),
    );
    check(call.run(
        || query_mount_data_cache_size(data_id.into(), StorageId::BUILT_IN_SYSTEM),
        |text, size| {
            let size = number_or_zero(size);
            write!(text, ", systemdataid: {:#x}, read_size: {size}", data_id.0)
        },
    ))
}

fn mount_system_data_as(
    name: &str,
    data_id: SystemDataId,
    mount_data: impl FnOnce(DataId, StorageId) -> Result,
) -> Result {
    mount(
        "MountSystemData",
        Target::SYSTEM,
        name,
        || mount_data(data_id.into(), StorageId::BUILT_IN_SYSTEM),
        |text| write!(text, ", systemdataid: {:#x}", data_id.0),
    )
}

/// Mounts data that are a part of the system, like its version.
pub fn mount_system_data(name: &str, data_id: SystemDataId) -> Result {
    mount_system_data_as(name, data_id, |data_id, storage_id| {
        mount_data(name, data_id, storage_id)
    })
}

/// Mounts data that are a part of the system and keeps the tables of the image in `cache`.
/// [`query_mount_system_data_cache_size`] tells how large it has to be.
#[doc(alias = "MountSystemData")]
pub fn mount_system_data_with_cache(name: &str, data_id: SystemDataId, cache: Vec<u8>) -> Result {
    mount_system_data_as(name, data_id, |data_id, storage_id| {
        mount_data_with_cache(name, data_id, storage_id, cache)
    })
}
