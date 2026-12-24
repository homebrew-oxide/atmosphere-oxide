// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;

use ams_ncm::{ContentManager, Path};
use ams_ncm_types::{ApplicationId, DataId, ProgramId, StorageId};
use ams_os::{Mutex, target_firmware};
use ams_results::{Result, lr};
use ams_sf::{InArray, InStruct, MapAlias, OutStruct, TargetFirmware};

use crate::interface::IAddOnContentLocationResolver;
use crate::registry::Registry;

struct State {
    storages: Registry<DataId, StorageId>,
    /// The second path is empty if there is only one.
    paths: Registry<DataId, [Path; 2]>,
}

impl State {
    fn retain_owners(&mut self, is_kept: impl Fn(ProgramId) -> bool) {
        self.storages.retain_owners(&is_kept);
        self.paths.retain_owners(&is_kept);
    }
}

/// Finds add-on contents that other programs registered.
#[doc(alias = "AddOnContentLocationResolverImpl")]
pub struct AddOnContentLocationResolverService {
    contents: Arc<dyn ContentManager>,
    state: Mutex<State>,
}

impl AddOnContentLocationResolverService {
    pub fn new(contents: Arc<dyn ContentManager>) -> Self {
        let storage_capacity = match target_firmware() {
            version if version >= TargetFirmware::V12_0_0 => 8,
            version if version >= TargetFirmware::V9_0_0 => 2,
            _ => 0x800,
        };
        Self {
            contents,
            state: Mutex::new(State {
                storages: Registry::new(storage_capacity),
                paths: Registry::new(8),
            }),
        }
    }

    fn installed_path(&self, state: &State, id: DataId) -> Result<Path> {
        let storage_id = state.storages.find(id);
        let storage_id = *storage_id.ok_or(lr::ADD_ON_CONTENT_NOT_FOUND)?;
        let database = self.contents.open_content_meta_database(storage_id)?;
        let content_id = database.latest_data(id)?;
        let storage = self.contents.open_content_storage(storage_id)?;
        storage.path(content_id)
    }

    fn register_paths(
        &self,
        id: DataId,
        application_id: ApplicationId,
        paths: [Path; 2],
    ) -> Result {
        let mut state = self.state.lock();
        // This is also an error for contents that are registered already.
        if state.paths.is_full() {
            return Err(lr::TOO_MANY_REGISTERED_PATHS);
        }
        if paths[0].as_bytes().is_empty() {
            return Err(lr::INVALID_PATH);
        }
        state.paths.insert(id, application_id.into(), paths)
    }
}

impl IAddOnContentLocationResolver for AddOnContentLocationResolverService {
    fn resolve_add_on_content_path(&self, mut path: OutStruct<'_, Path>, id: DataId) -> Result {
        let state = self.state.lock();
        let found = match self.installed_path(&state, id) {
            Err(lr::ADD_ON_CONTENT_NOT_FOUND) => {
                let paths = state.paths.find(id);
                paths.ok_or(lr::ADD_ON_CONTENT_NOT_FOUND)?[0]
            }
            found => found?,
        };
        path.write(&found);
        Ok(())
    }

    fn register_add_on_content_storage_deprecated(
        &self,
        id: DataId,
        storage_id: StorageId,
    ) -> Result {
        self.register_add_on_content_storage(id, ApplicationId::INVALID, storage_id)
    }

    fn register_add_on_content_storage(
        &self,
        id: DataId,
        application_id: ApplicationId,
        storage_id: StorageId,
    ) -> Result {
        let mut state = self.state.lock();
        state.storages.insert(id, application_id.into(), storage_id)
    }

    fn unregister_all_add_on_content_path(&self) -> Result {
        let mut state = self.state.lock();
        state.storages.clear();
        state.paths.clear();
        Ok(())
    }

    fn refresh_application_add_on_content(&self, ids: InArray<'_, ApplicationId>) -> Result {
        let is_kept = |owner_id| ids.iter().any(|id| ProgramId::from(id) == owner_id);
        self.state.lock().retain_owners(is_kept);
        Ok(())
    }

    fn unregister_application_add_on_content(&self, id: ApplicationId) -> Result {
        let id = ProgramId::from(id);
        self.state.lock().retain_owners(|owner_id| owner_id != id);
        Ok(())
    }

    fn registered_add_on_content_paths(
        &self,
        mut path: OutStruct<'_, Path, MapAlias>,
        mut path2: OutStruct<'_, Path, MapAlias>,
        id: DataId,
    ) -> Result {
        let state = self.state.lock();
        let paths = match state.paths.find(id) {
            Some(paths) => *paths,
            None => [self.installed_path(&state, id)?, Path::EMPTY],
        };
        path.write(&paths[0]);
        path2.write(&paths[1]);
        Ok(())
    }

    fn register_add_on_content_path(
        &self,
        id: DataId,
        application_id: ApplicationId,
        path: InStruct<'_, Path, MapAlias>,
    ) -> Result {
        self.register_paths(id, application_id, [path.read(), Path::EMPTY])
    }

    fn register_add_on_content_paths(
        &self,
        id: DataId,
        application_id: ApplicationId,
        path: InStruct<'_, Path, MapAlias>,
        path2: InStruct<'_, Path, MapAlias>,
    ) -> Result {
        self.register_paths(id, application_id, [path.read(), path2.read()])
    }
}
