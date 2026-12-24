// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The objects of the two services.

use alloc::boxed::Box;

use ams_results::{Result, sprofile};
use ams_sf::{InBuffer, Object, OutArray, OutBuffer, Pointer};
use bytemuck::allocation::try_zeroed_box;
use bytemuck::{Pod, bytes_of_mut};

use crate::interface::*;
use crate::server::Profiles;
use crate::types::{HashKey, MetadataPayload, ProfileUrl, ValueType};

/// Copies a structure that is too large for the stack.
///
/// The rest is zero if the client sent less than a whole structure.
fn read<T: Pod>(buffer: &InBuffer<'_>) -> Result<Box<T>> {
    let mut value: Box<T> = try_zeroed_box().map_err(|_| sprofile::ALLOCATION_FAILED)?;
    buffer.copy_to(bytes_of_mut(&mut *value));
    Ok(value)
}

/// The first object of a service.
#[doc(alias = "ServiceGetter")]
pub(crate) struct Getter {
    pub profiles: &'static Profiles,
    pub is_for_bg_agent: bool,
}

impl IServiceGetter for Getter {
    fn get_service_for_system_process(
        &self,
    ) -> Result<Object<dyn ISprofileServiceForSystemProcess>> {
        Ok(self.profiles.system_process())
    }

    fn get_service_for_bg_agent(&self) -> Result<Object<dyn ISprofileServiceForBgAgent>> {
        match self.is_for_bg_agent {
            true => Ok(self.profiles.bg_agent()),
            false => Err(sprofile::NOT_PERMITTED),
        }
    }
}

impl ISprofileServiceForBgAgent for Profiles {
    fn open_profile_importer(&self) -> Result<Object<dyn IProfileImporter>> {
        let owner = self.owner()?;
        // As upstream, dropping this after an error also ends the import of another client.
        let importer = Importer(owner);
        self.open_import()?;
        let object = owner.importer_objects.insert(importer);
        object.ok_or(sprofile::ALLOCATION_FAILED)
    }

    fn profile_download_url_list(
        &self,
        mut urls: OutArray<'_, ProfileUrl>,
        metadata: InBuffer<'_>,
    ) -> Result<u32> {
        let payload: Box<MetadataPayload> = read(&metadata)?;
        let entries = payload.metadata.entries();
        if urls.len() < payload.metadata.num_entries as usize {
            return Err(sprofile::INVALID_ARGUMENT);
        }
        self.with_metadata(|metadata| {
            let mut count = 0;
            for (entry, url) in entries.iter().zip(&payload.profile_urls) {
                let has_profile = metadata
                    .is_some_and(|metadata| metadata.contains(entry.profile, entry.revision));
                if !has_profile {
                    urls.set(count, url);
                    count += 1;
                }
            }
            count as u32
        })
    }

    fn metadata_newness(&self, revision_key: HashKey) -> Result<bool> {
        self.with_metadata(|metadata| {
            metadata.is_none_or(|metadata| metadata.revision_key != revision_key)
        })
    }

    fn clear_save_data_for_test(&self) -> Result {
        self.reset_save_data()
    }
}

/// Imports the profiles of a client. Everything without a commit goes away with it.
#[doc(alias = "ProfileImporterImpl")]
pub(crate) struct Importer(&'static Profiles);

impl Drop for Importer {
    fn drop(&mut self) {
        self.0.close_import();
    }
}

impl IProfileImporter for Importer {
    fn import_profile(&self, profile: InBuffer<'_>) -> Result {
        self.0.import_profile(&*read(&profile)?)
    }

    fn commit(&self) -> Result {
        self.0.commit()
    }

    fn import_metadata(&self, metadata: InBuffer<'_>) -> Result {
        self.0.import_metadata(&*read(&metadata)?)
    }
}

impl ISprofileServiceForSystemProcess for Profiles {
    fn open_profile_reader(&self) -> Result<Object<dyn IProfileReader>> {
        Ok(Object::from_static(self.owner()?))
    }

    fn open_profile_update_observer(&self) -> Result<Object<dyn IProfileUpdateObserver>> {
        let owner = self.owner()?;
        let object = owner.observer_objects.insert(self.observers.open(owner)?);
        object.ok_or(sprofile::ALLOCATION_FAILED)
    }

    fn open_profile_controller_for_debug(&self) -> Result<Object<dyn IProfileControllerForDebug>> {
        if !self.is_debug_mode() {
            return Err(sprofile::NOT_PERMITTED);
        }
        Ok(Object::from_static(self.owner()?))
    }
}

/// Upstream has no arrays either. Since 23.0.0 other system modules use other commands.
impl IProfileReader for Profiles {
    fn int64_value(&self, profile: HashKey, key: HashKey) -> Result<i64> {
        Ok(self.value(profile, key, ValueType::S64)?.cast_signed())
    }

    fn uint64_value(&self, profile: HashKey, key: HashKey) -> Result<u64> {
        self.value(profile, key, ValueType::U64)
    }

    fn int32_value(&self, profile: HashKey, key: HashKey) -> Result<i32> {
        Ok(self.value(profile, key, ValueType::S32)? as i32)
    }

    fn uint32_value(&self, profile: HashKey, key: HashKey) -> Result<u32> {
        Ok(self.value(profile, key, ValueType::U32)? as u32)
    }

    fn boolean_value(&self, profile: HashKey, key: HashKey) -> Result<u8> {
        Ok(self.value(profile, key, ValueType::BYTE)? as u8)
    }

    fn any_value(&self, _: HashKey, _: HashKey) -> Result<u64> {
        Ok(0)
    }

    fn int8_value_array(&self, _: OutBuffer<'_>, _: HashKey, _: HashKey) -> Result<u32> {
        Ok(0)
    }

    fn int64_value_array(&self, _: OutBuffer<'_, Pointer>, _: HashKey, _: HashKey) -> Result<u32> {
        Ok(0)
    }

    fn uint64_value_array(&self, _: OutBuffer<'_, Pointer>, _: HashKey, _: HashKey) -> Result<u32> {
        Ok(0)
    }

    fn int32_value_array(&self, _: OutBuffer<'_, Pointer>, _: HashKey, _: HashKey) -> Result<u32> {
        Ok(0)
    }

    fn uint32_value_array(&self, _: OutBuffer<'_, Pointer>, _: HashKey, _: HashKey) -> Result<u32> {
        Ok(0)
    }

    fn uint8_value_array(&self, _: OutBuffer<'_, Pointer>, _: HashKey, _: HashKey) -> Result<u32> {
        Ok(0)
    }

    fn any_value_array(&self, _: OutBuffer<'_, Pointer>, _: HashKey, _: HashKey) -> Result<u32> {
        Ok(0)
    }
}

impl IProfileControllerForDebug for Profiles {
    fn clear_save_data(&self) -> Result {
        self.reset_save_data()
    }

    fn query_value(&self, profile: HashKey, key: HashKey) -> Result<(ValueType, u64)> {
        let entry = self.entry(profile, key)?;
        Ok((entry.value_type, entry.value))
    }

    fn query_value_array(
        &self,
        _: OutBuffer<'_>,
        _: HashKey,
        _: HashKey,
    ) -> Result<(ValueType, u32)> {
        Ok((ValueType::default(), 0))
    }
}
