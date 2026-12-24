// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_ncm::ContentManager;
use ams_ncm_types::StorageId;
use ams_os::Mutex;
use ams_results::{Result, lr, ncm};
use ams_sf::{InArray, MapAlias, Object, ObjectPool};

use crate::add_on_content::AddOnContentLocationResolverService;
use crate::interface::{
    IAddOnContentLocationResolver, ILocationResolver, ILocationResolverManager,
    IRegisteredLocationResolver,
};
use crate::registered::RegisteredLocationResolverService;
use crate::resolver::LocationResolverService;

/// The number of storages that can have a resolver.
const STORAGES: usize = 5;

/// Memory for the resolvers of one [`LocationResolverManagerService`].
#[derive(Debug, Default)]
pub struct ResolverPools {
    resolvers: ObjectPool<LocationResolverService, STORAGES>,
    registered: ObjectPool<RegisteredLocationResolverService, 1>,
    add_on_content: ObjectPool<AddOnContentLocationResolverService, 1>,
}

impl ResolverPools {
    pub const fn new() -> Self {
        Self {
            resolvers: ObjectPool::new(),
            registered: ObjectPool::new(),
            add_on_content: ObjectPool::new(),
        }
    }
}

struct State {
    resolvers: Vec<(StorageId, Object<dyn ILocationResolver>)>,
    /// The storages whose resolvers are enabled even if those without a setting are not.
    enabled: Vec<StorageId>,
    is_enabled_by_default: bool,
    registered: Option<Object<dyn IRegisteredLocationResolver>>,
    add_on_content: Option<Object<dyn IAddOnContentLocationResolver>>,
}

impl State {
    fn find(&self, storage_id: StorageId) -> Option<&Object<dyn ILocationResolver>> {
        let mut resolvers = self.resolvers.iter();
        let (_, resolver) = resolvers.find(|(id, _)| *id == storage_id)?;
        Some(resolver)
    }
}

/// Serves [`ILocationResolverManager`]. All clients share the resolvers.
#[doc(alias = "LocationResolverManagerImpl")]
pub struct LocationResolverManagerService {
    contents: Arc<dyn ContentManager>,
    pools: &'static ResolverPools,
    state: Mutex<State>,
}

impl LocationResolverManagerService {
    /// Finds programs in the storages that `contents` opens. The pools must not have another user.
    pub fn new(contents: Arc<dyn ContentManager>, pools: &'static ResolverPools) -> Self {
        Self {
            contents,
            pools,
            state: Mutex::new(State {
                resolvers: Vec::new(),
                enabled: Vec::new(),
                is_enabled_by_default: true,
                registered: None,
                add_on_content: None,
            }),
        }
    }
}

impl fmt::Debug for LocationResolverManagerService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocationResolverManagerService")
            .finish_non_exhaustive()
    }
}

#[doc(alias = "IsAcceptableStorageId")]
fn can_be_enabled(storage_id: StorageId) -> bool {
    match storage_id {
        StorageId::HOST | StorageId::GAME_CARD => true,
        StorageId::ANY => false,
        _ => storage_id.is_installable(),
    }
}

impl ILocationResolverManager for LocationResolverManagerService {
    fn open_location_resolver(
        &self,
        storage_id: StorageId,
    ) -> Result<Object<dyn ILocationResolver>> {
        let mut state = self.state.lock();
        if let Some(resolver) = state.find(storage_id) {
            return Ok(resolver.clone());
        }
        let resolver = if storage_id == StorageId::HOST {
            LocationResolverService::new()
        } else {
            let is_enabled = state.is_enabled_by_default || state.enabled.contains(&storage_id);
            LocationResolverService::with_contents(self.contents.clone(), storage_id, is_enabled)?
        };
        let resolver: Object<dyn ILocationResolver> = self
            .pools
            .resolvers
            .insert(resolver)
            .ok_or(ncm::ALLOCATION_FAILED)?;
        state.resolvers.push((storage_id, resolver.clone()));
        Ok(resolver)
    }

    fn open_registered_location_resolver(&self) -> Result<Object<dyn IRegisteredLocationResolver>> {
        let mut state = self.state.lock();
        if state.registered.is_none() {
            let resolver = RegisteredLocationResolverService::new();
            state.registered = self.pools.registered.insert(resolver);
        }
        state.registered.clone().ok_or(ncm::ALLOCATION_FAILED)
    }

    fn refresh_location_resolver(&self, storage_id: StorageId) -> Result {
        let state = self.state.lock();
        let resolver = state.find(storage_id).ok_or(lr::UNKNOWN_STORAGE_ID)?;
        if storage_id != StorageId::HOST {
            // The resolver keeps what it has if the storage is gone.
            let _ = resolver.refresh();
        }
        Ok(())
    }

    fn open_add_on_content_location_resolver(
        &self,
    ) -> Result<Object<dyn IAddOnContentLocationResolver>> {
        let mut state = self.state.lock();
        if state.add_on_content.is_none() {
            let resolver = AddOnContentLocationResolverService::new(self.contents.clone());
            state.add_on_content = self.pools.add_on_content.insert(resolver);
        }
        state.add_on_content.clone().ok_or(ncm::ALLOCATION_FAILED)
    }

    fn set_enabled(&self, storage_ids: InArray<'_, StorageId, MapAlias>) -> Result {
        let mut state = self.state.lock();
        state.is_enabled_by_default = false;
        for storage_id in storage_ids.iter() {
            if !can_be_enabled(storage_id) {
                return Err(lr::UNKNOWN_STORAGE_ID);
            }
            if !state.enabled.contains(&storage_id) {
                state.enabled.push(storage_id);
            }
        }
        for (storage_id, resolver) in &state.resolvers {
            if !storage_ids.iter().any(|id| id == *storage_id) {
                resolver.disable()?;
            }
        }
        Ok(())
    }
}
