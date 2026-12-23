// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The traits of this crate over sessions with the service.

use alloc::sync::Arc;

use ams_fs::{ContentAttributes, ContentStorageId, try_arc};
use ams_ncm_types::{
    ApplicationContentMetaKey, ApplicationId, ContentId, ContentInstallType, ContentMetaKey,
    ContentMetaPlatform, ContentMetaType, ContentType, PlaceHolderId, ProgramId, StorageId,
};
use ams_os::target_firmware;
use ams_results::{Result, ncm, svc};
use ams_sf::{Session, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};

use crate::interface::{ContentManagerClient, ContentMetaDatabaseClient, ContentStorageClient};
use crate::{
    ContentInfo, ContentManager, ContentMetaAttributes, ContentMetaDatabase, ContentMetaInfo,
    ContentStorage, ListCount, MemoryReport, Path, RightsId,
};

fn written(count: i32, capacity: usize) -> usize {
    usize::try_from(count).unwrap_or(0).min(capacity)
}

fn list_count((total, count): (i32, i32), capacity: usize) -> ListCount {
    ListCount {
        written: written(count, capacity),
        total: usize::try_from(total).unwrap_or(0),
    }
}

/// A session with the service `ncm`.
#[doc(alias("RemoteContentManagerImpl", "NcmService"))]
#[derive(Debug)]
pub struct RemoteContentManager(ContentManagerClient<Session>);

impl RemoteContentManager {
    #[doc(alias = "Initialize")]
    pub fn new(services: &ServiceManager) -> Result<Self> {
        let handle = services.get_service(ServiceName::new("ncm"))?;
        Ok(Session::new(handle)?.into())
    }
}

impl From<Session> for RemoteContentManager {
    fn from(session: Session) -> Self {
        Self(session.into())
    }
}

impl ContentManager for RemoteContentManager {
    fn create_content_storage(&self, storage_id: StorageId) -> Result {
        self.0.create_content_storage(storage_id)
    }

    fn create_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.0.create_content_meta_database(storage_id)
    }

    fn verify_content_storage(&self, storage_id: StorageId) -> Result {
        self.0.verify_content_storage(storage_id)
    }

    fn verify_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.0.verify_content_meta_database(storage_id)
    }

    fn open_content_storage(&self, storage_id: StorageId) -> Result<Arc<dyn ContentStorage>> {
        let client = self.0.open_content_storage(storage_id)?;
        let storage = RemoteContentStorage(client.ok_or(svc::INVALID_HANDLE)?);
        Ok(try_arc(storage, ncm::ALLOCATION_FAILED)?)
    }

    fn open_content_meta_database(
        &self,
        storage_id: StorageId,
    ) -> Result<Arc<dyn ContentMetaDatabase>> {
        let client = self.0.open_content_meta_database(storage_id)?;
        let database = RemoteContentMetaDatabase(client.ok_or(svc::INVALID_HANDLE)?);
        Ok(try_arc(database, ncm::ALLOCATION_FAILED)?)
    }

    fn cleanup_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.0.cleanup_content_meta_database(storage_id)
    }

    fn activate_content_storage(&self, storage_id: StorageId) -> Result {
        self.0.activate_content_storage(storage_id)
    }

    fn inactivate_content_storage(&self, storage_id: StorageId) -> Result {
        self.0.inactivate_content_storage(storage_id)
    }

    /// Does nothing on 1.0.0, where databases are always active.
    fn activate_content_meta_database(&self, storage_id: StorageId) -> Result {
        if target_firmware() < TargetFirmware::V2_0_0 {
            return Ok(());
        }
        self.0.activate_content_meta_database(storage_id)
    }

    /// Does nothing on 1.0.0, where databases are always active.
    fn inactivate_content_meta_database(&self, storage_id: StorageId) -> Result {
        if target_firmware() < TargetFirmware::V2_0_0 {
            return Ok(());
        }
        self.0.inactivate_content_meta_database(storage_id)
    }

    fn invalidate_rights_id_cache(&self) -> Result {
        self.0.invalidate_rights_id_cache()
    }

    fn memory_report(&self) -> Result<MemoryReport> {
        self.0.memory_report()
    }

    fn activate_fs_content_storage(&self, storage_id: ContentStorageId) -> Result {
        self.0.activate_fs_content_storage(storage_id)
    }
}

/// A content storage of the service.
#[doc(alias("RemoteContentStorageImpl", "NcmContentStorage"))]
#[derive(Debug)]
pub struct RemoteContentStorage(ContentStorageClient<Session>);

impl From<Session> for RemoteContentStorage {
    fn from(session: Session) -> Self {
        Self(session.into())
    }
}

/// Returns whether the ID of the placeholder comes first, and whether requests have attributes.
fn has_place_holder_first() -> bool {
    target_firmware() >= TargetFirmware::V16_0_0
}

impl ContentStorage for RemoteContentStorage {
    fn generate_place_holder_id(&self) -> Result<PlaceHolderId> {
        self.0.generate_place_holder_id()
    }

    fn create_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        content_id: ContentId,
        size: i64,
    ) -> Result {
        if has_place_holder_first() {
            self.0
                .create_place_holder(place_holder_id, content_id, size)
        } else {
            self.0
                .create_place_holder_deprecated(content_id, place_holder_id, size)
        }
    }

    fn delete_place_holder(&self, place_holder_id: PlaceHolderId) -> Result {
        self.0.delete_place_holder(place_holder_id)
    }

    fn has_place_holder(&self, place_holder_id: PlaceHolderId) -> Result<bool> {
        self.0.has_place_holder(place_holder_id)
    }

    fn write_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        offset: i64,
        data: &[u8],
    ) -> Result {
        self.0.write_place_holder(place_holder_id, offset, data)
    }

    fn register(&self, place_holder_id: PlaceHolderId, content_id: ContentId) -> Result {
        if has_place_holder_first() {
            self.0.register(place_holder_id, content_id)
        } else {
            self.0.register_deprecated(content_id, place_holder_id)
        }
    }

    fn delete(&self, content_id: ContentId) -> Result {
        self.0.delete(content_id)
    }

    fn has(&self, content_id: ContentId) -> Result<bool> {
        self.0.has(content_id)
    }

    fn path(&self, content_id: ContentId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0.path(&mut path, content_id)?;
        Ok(path)
    }

    fn place_holder_path(&self, place_holder_id: PlaceHolderId) -> Result<Path> {
        let mut path = Path::EMPTY;
        self.0.place_holder_path(&mut path, place_holder_id)?;
        Ok(path)
    }

    fn cleanup_all_place_holder(&self) -> Result {
        self.0.cleanup_all_place_holder()
    }

    fn list_place_holder(&self, ids: &mut [PlaceHolderId]) -> Result<usize> {
        let capacity = ids.len();
        Ok(written(self.0.list_place_holder(ids)?, capacity))
    }

    fn content_count(&self) -> Result<i32> {
        self.0.content_count()
    }

    fn list_content_id(&self, ids: &mut [ContentId], offset: i32) -> Result<usize> {
        let capacity = ids.len();
        Ok(written(self.0.list_content_id(ids, offset)?, capacity))
    }

    fn size_from_content_id(&self, content_id: ContentId) -> Result<i64> {
        self.0.size_from_content_id(content_id)
    }

    fn disable_forcibly(&self) -> Result {
        self.0.disable_forcibly()
    }

    fn revert_to_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        old_content_id: ContentId,
        new_content_id: ContentId,
    ) -> Result {
        if has_place_holder_first() {
            self.0
                .revert_to_place_holder(place_holder_id, old_content_id, new_content_id)
        } else {
            self.0.revert_to_place_holder_deprecated(
                old_content_id,
                new_content_id,
                place_holder_id,
            )
        }
    }

    fn set_place_holder_size(&self, place_holder_id: PlaceHolderId, size: i64) -> Result {
        self.0.set_place_holder_size(place_holder_id, size)
    }

    fn read_content_id_file(
        &self,
        buffer: &mut [u8],
        content_id: ContentId,
        offset: i64,
    ) -> Result {
        self.0.read_content_id_file(buffer, content_id, offset)
    }

    /// Before 16.0.0 the service ignores the attributes, and before 3.0.0 it does not know the
    /// generation of the key.
    fn rights_id_from_place_holder_id(
        &self,
        place_holder_id: PlaceHolderId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        let version = target_firmware();
        if version >= TargetFirmware::V16_0_0 {
            self.0
                .rights_id_from_place_holder_id(place_holder_id, attributes)
        } else if version >= TargetFirmware::V3_0_0 {
            self.0
                .rights_id_from_place_holder_id_deprecated2(place_holder_id)
        } else {
            self.0
                .rights_id_from_place_holder_id_deprecated(place_holder_id)
                .map(|id| RightsId::new(id, 0))
        }
    }

    /// Before 16.0.0 the service ignores the attributes, and before 3.0.0 it does not know the
    /// generation of the key.
    fn rights_id_from_content_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        let version = target_firmware();
        if version >= TargetFirmware::V16_0_0 {
            self.0.rights_id_from_content_id(content_id, attributes)
        } else if version >= TargetFirmware::V3_0_0 {
            self.0.rights_id_from_content_id_deprecated2(content_id)
        } else {
            self.0
                .rights_id_from_content_id_deprecated(content_id)
                .map(|id| RightsId::new(id, 0))
        }
    }

    fn write_content_for_debug(&self, content_id: ContentId, offset: i64, data: &[u8]) -> Result {
        self.0.write_content_for_debug(content_id, offset, data)
    }

    fn free_space_size(&self) -> Result<i64> {
        self.0.free_space_size()
    }

    fn total_space_size(&self) -> Result<i64> {
        self.0.total_space_size()
    }

    fn flush_place_holder(&self) -> Result {
        self.0.flush_place_holder()
    }

    fn size_from_place_holder_id(&self, place_holder_id: PlaceHolderId) -> Result<i64> {
        self.0.size_from_place_holder_id(place_holder_id)
    }

    fn repair_invalid_file_attribute(&self) -> Result {
        self.0.repair_invalid_file_attribute()
    }

    fn rights_id_from_place_holder_id_with_cache(
        &self,
        place_holder_id: PlaceHolderId,
        cache_content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        if has_place_holder_first() {
            self.0.rights_id_from_place_holder_id_with_cache(
                place_holder_id,
                cache_content_id,
                attributes,
            )
        } else {
            self.0.rights_id_from_place_holder_id_with_cache_deprecated(
                cache_content_id,
                place_holder_id,
            )
        }
    }

    fn register_path(&self, content_id: ContentId, path: &Path) -> Result {
        self.0.register_path(content_id, path)
    }

    fn clear_registered_path(&self) -> Result {
        self.0.clear_registered_path()
    }

    fn program_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<ProgramId> {
        self.0.program_id(content_id, attributes)
    }
}

/// A database of the service.
#[doc(alias("RemoteContentMetaDatabaseImpl", "NcmContentMetaDatabase"))]
#[derive(Debug)]
pub struct RemoteContentMetaDatabase(ContentMetaDatabaseClient<Session>);

impl From<Session> for RemoteContentMetaDatabase {
    fn from(session: Session) -> Self {
        Self(session.into())
    }
}

impl ContentMetaDatabase for RemoteContentMetaDatabase {
    fn set(&self, key: ContentMetaKey, value: &[u8]) -> Result {
        self.0.set(key, value)
    }

    fn get(&self, key: ContentMetaKey, value: &mut [u8]) -> Result<usize> {
        self.0.get(key, value).map(|size| size as usize)
    }

    fn remove(&self, key: ContentMetaKey) -> Result {
        self.0.remove(key)
    }

    fn content_id_by_type(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
    ) -> Result<ContentId> {
        self.0.content_id_by_type(key, content_type)
    }

    fn list_content_info(
        &self,
        infos: &mut [ContentInfo],
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<usize> {
        let capacity = infos.len();
        let count = self.0.list_content_info(infos, key, offset)?;
        Ok(written(count, capacity))
    }

    fn list(
        &self,
        keys: &mut [ContentMetaKey],
        content_type: ContentMetaType,
        application_id: ApplicationId,
        min: u64,
        max: u64,
        install_type: ContentInstallType,
    ) -> Result<ListCount> {
        let capacity = keys.len();
        let counts = self
            .0
            .list(keys, content_type, application_id, min, max, install_type)?;
        Ok(list_count(counts, capacity))
    }

    fn latest_content_meta_key(&self, id: u64) -> Result<ContentMetaKey> {
        self.0.latest_content_meta_key(id)
    }

    fn list_application(
        &self,
        keys: &mut [ApplicationContentMetaKey],
        content_type: ContentMetaType,
    ) -> Result<ListCount> {
        let capacity = keys.len();
        let counts = self.0.list_application(keys, content_type)?;
        Ok(list_count(counts, capacity))
    }

    fn has(&self, key: ContentMetaKey) -> Result<bool> {
        self.0.has(key)
    }

    fn has_all(&self, keys: &[ContentMetaKey]) -> Result<bool> {
        self.0.has_all(keys)
    }

    fn size(&self, key: ContentMetaKey) -> Result<usize> {
        self.0.size(key).map(|size| size as usize)
    }

    fn required_system_version(&self, key: ContentMetaKey) -> Result<u32> {
        self.0.required_system_version(key)
    }

    fn patch_content_meta_id(&self, key: ContentMetaKey) -> Result<u64> {
        self.0.patch_content_meta_id(key)
    }

    fn disable_forcibly(&self) -> Result {
        self.0.disable_forcibly()
    }

    fn lookup_orphan_content(&self, orphaned: &mut [bool], content_ids: &[ContentId]) -> Result {
        assert_eq!(orphaned.len(), content_ids.len());
        let mut bytes = [0; 0x100];
        for (orphaned, content_ids) in orphaned
            .chunks_mut(bytes.len())
            .zip(content_ids.chunks(0x100))
        {
            let bytes = &mut bytes[..orphaned.len()];
            self.0.lookup_orphan_content(bytes, content_ids)?;
            for (orphaned, &byte) in orphaned.iter_mut().zip(&*bytes) {
                *orphaned = byte != 0;
            }
        }
        Ok(())
    }

    fn commit(&self) -> Result {
        self.0.commit()
    }

    fn has_content(&self, key: ContentMetaKey, content_id: ContentId) -> Result<bool> {
        self.0.has_content(key, content_id)
    }

    fn list_content_meta_info(
        &self,
        infos: &mut [ContentMetaInfo],
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<usize> {
        let capacity = infos.len();
        let count = self.0.list_content_meta_info(infos, key, offset)?;
        Ok(written(count, capacity))
    }

    fn attributes(&self, key: ContentMetaKey) -> Result<ContentMetaAttributes> {
        self.0.attributes(key)
    }

    fn required_application_version(&self, key: ContentMetaKey) -> Result<u32> {
        self.0.required_application_version(key)
    }

    fn content_id_by_type_and_id_offset(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
        id_offset: u8,
    ) -> Result<ContentId> {
        self.0
            .content_id_by_type_and_id_offset(key, content_type, id_offset)
    }

    fn count(&self) -> Result<u32> {
        self.0.count()
    }

    fn owner_application_id(&self, key: ContentMetaKey) -> Result<ApplicationId> {
        self.0.owner_application_id(key)
    }

    fn content_accessibilities(&self, key: ContentMetaKey) -> Result<u8> {
        self.0.content_accessibilities(key)
    }

    fn content_info_by_type(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
    ) -> Result<ContentInfo> {
        self.0.content_info_by_type(key, content_type)
    }

    fn content_info_by_type_and_id_offset(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
        id_offset: u8,
    ) -> Result<ContentInfo> {
        self.0
            .content_info_by_type_and_id_offset(key, content_type, id_offset)
    }

    fn platform(&self, key: ContentMetaKey) -> Result<ContentMetaPlatform> {
        self.0.platform(key)
    }

    fn has_attributes(&self, mask: ContentMetaAttributes) -> Result<ContentMetaAttributes> {
        self.0.has_attributes(mask)
    }
}
