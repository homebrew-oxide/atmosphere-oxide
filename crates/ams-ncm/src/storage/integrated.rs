// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_fs::ContentAttributes;
use ams_ncm_types::{ContentId, PlaceHolderId, ProgramId};
use ams_os::Mutex;
use ams_results::{Result, ncm};

use super::refuse;
use crate::integrated_list::IntegratedList;
use crate::{ContentStorage, Path, RightsId};

struct State {
    storages: IntegratedList<dyn ContentStorage>,
    is_disabled: bool,
}

/// Several storages that look like one. Nothing can be installed there.
#[doc(alias = "IntegratedContentStorageImpl")]
pub struct IntegratedContentStorage(Mutex<State>);

impl IntegratedContentStorage {
    pub const fn new() -> Self {
        Self(Mutex::new(State {
            storages: IntegratedList::new(),
            is_disabled: false,
        }))
    }

    /// Adds a storage, or replaces the one with the same number. Lower numbers come first.
    pub fn add(&self, number: u8, storage: Arc<dyn ContentStorage>) {
        self.0.lock().storages.add(number, storage);
    }

    /// Asks the first storage that has the content.
    fn find<R>(
        &self,
        content_id: ContentId,
        mut f: impl FnMut(&dyn ContentStorage) -> Result<R>,
    ) -> Result<R> {
        self.enabled(|storages| {
            storages.try_each(ncm::CONTENT_NOT_FOUND, |storage| {
                if !storage.has(content_id)? {
                    return Err(ncm::CONTENT_NOT_FOUND);
                }
                f(storage)
            })
        })
    }

    fn enabled<R>(
        &self,
        f: impl FnOnce(&IntegratedList<dyn ContentStorage>) -> Result<R>,
    ) -> Result<R> {
        let state = self.0.lock();
        if state.is_disabled {
            return Err(ncm::INVALID_CONTENT_STORAGE);
        }
        f(&state.storages)
    }
}

impl Default for IntegratedContentStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl ContentStorage for IntegratedContentStorage {
    refuse!(
        ncm::INVALID_OPERATION;
        generate_place_holder_id,
        create_place_holder,
        delete_place_holder,
        write_place_holder,
        register,
        delete,
        place_holder_path,
        revert_to_place_holder,
        set_place_holder_size,
        rights_id_from_place_holder_id,
        write_content_for_debug,
        flush_place_holder,
        size_from_place_holder_id,
        rights_id_from_place_holder_id_with_cache,
        register_path,
        clear_registered_path,
    );

    fn has_place_holder(&self, _: PlaceHolderId) -> Result<bool> {
        Ok(false)
    }

    /// Fails with [`CONTENT_NOT_FOUND`](ncm::CONTENT_NOT_FOUND) if no storage has the content.
    fn has(&self, content_id: ContentId) -> Result<bool> {
        self.enabled(|storages| {
            if storages.iter().next().is_none() {
                return Ok(false);
            }
            storages.try_each(ncm::CONTENT_NOT_FOUND, |storage| {
                if !storage.has(content_id)? {
                    return Err(ncm::CONTENT_NOT_FOUND);
                }
                Ok(true)
            })
        })
    }

    fn path(&self, content_id: ContentId) -> Result<Path> {
        self.find(content_id, |storage| storage.path(content_id))
    }

    fn cleanup_all_place_holder(&self) -> Result {
        Ok(())
    }

    fn list_place_holder(&self, _: &mut [PlaceHolderId]) -> Result<usize> {
        Ok(0)
    }

    fn content_count(&self) -> Result<i32> {
        Ok(0)
    }

    fn list_content_id(&self, _: &mut [ContentId], _: i32) -> Result<usize> {
        Ok(0)
    }

    fn size_from_content_id(&self, content_id: ContentId) -> Result<i64> {
        self.find(content_id, |storage| {
            storage.size_from_content_id(content_id)
        })
    }

    fn disable_forcibly(&self) -> Result {
        self.0.lock().is_disabled = true;
        Ok(())
    }

    fn read_content_id_file(
        &self,
        buffer: &mut [u8],
        content_id: ContentId,
        offset: i64,
    ) -> Result {
        self.find(content_id, |storage| {
            storage.read_content_id_file(buffer, content_id, offset)
        })
    }

    fn rights_id_from_content_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        self.find(content_id, |storage| {
            storage.rights_id_from_content_id(content_id, attributes)
        })
    }

    fn free_space_size(&self) -> Result<i64> {
        Ok(0)
    }

    fn total_space_size(&self) -> Result<i64> {
        self.enabled(|storages| storages.iter().map(ContentStorage::total_space_size).sum())
    }

    fn repair_invalid_file_attribute(&self) -> Result {
        Ok(())
    }

    fn program_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<ProgramId> {
        self.find(content_id, |storage| {
            storage.program_id(content_id, attributes)
        })
    }
}

impl fmt::Debug for IntegratedContentStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IntegratedContentStorage")
            .finish_non_exhaustive()
    }
}
