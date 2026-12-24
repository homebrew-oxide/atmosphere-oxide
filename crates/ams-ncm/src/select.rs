// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Which storage an installation uses.

use ams_ncm_types::{PatchId, StorageId};
use ams_results::{Result, ncm};

use crate::ContentManager;

/// Returns the storages that `storage_id` stands for. [`ANY`](StorageId::ANY) prefers the SD card.
///
/// # Panics
///
/// Panics if nothing can be installed there.
#[doc(alias = "GetStorageList")]
pub const fn storage_list(storage_id: StorageId) -> &'static [StorageId] {
    match storage_id {
        StorageId::BUILT_IN_SYSTEM => &[StorageId::BUILT_IN_SYSTEM],
        StorageId::BUILT_IN_USER => &[StorageId::BUILT_IN_USER],
        StorageId::SD_CARD => &[StorageId::SD_CARD],
        StorageId::ANY => &[StorageId::SD_CARD, StorageId::BUILT_IN_USER],
        _ => panic!("nothing can be installed there"),
    }
}

/// Finds a storage with more free space than `required_size`.
///
/// # Panics
///
/// Panics if nothing can be installed at `storage_id`.
pub fn select_downloadable_storage(
    manager: &dyn ContentManager,
    storage_id: StorageId,
    required_size: i64,
) -> Result<StorageId> {
    for &candidate in storage_list(storage_id) {
        if manager.open_content_meta_database(candidate).is_err() {
            continue;
        }
        let Ok(storage) = manager.open_content_storage(candidate) else {
            continue;
        };
        if storage.free_space_size()? > required_size {
            return Ok(candidate);
        }
    }
    Err(ncm::NOT_ENOUGH_INSTALL_SPACE)
}

/// Finds the storage with the latest version of a patch. Without one, this is `storage_id`.
///
/// # Panics
///
/// Panics if nothing can be installed at `storage_id`.
pub fn select_patch_storage(
    manager: &dyn ContentManager,
    storage_id: StorageId,
    patch_id: PatchId,
) -> Result<StorageId> {
    let mut latest = (0, storage_id);
    for &candidate in storage_list(storage_id) {
        let Ok(database) = manager.open_content_meta_database(candidate) else {
            continue;
        };
        match database.latest_content_meta_key(patch_id.0) {
            Ok(key) if key.version > latest.0 => latest = (key.version, candidate),
            Ok(_) => {}
            Err(error) if error.code() == ncm::CONTENT_META_NOT_FOUND => {}
            Err(error) => return Err(error),
        }
    }
    Ok(latest.1)
}
