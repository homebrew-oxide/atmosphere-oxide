// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The interfaces of the service over the traits of this crate.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::{ContentAttributes, ContentStorageId, try_buffer};
use ams_ncm_types::{
    ApplicationContentMetaKey, ApplicationId, ContentId, ContentInstallType, ContentMetaKey,
    ContentMetaPlatform, ContentMetaType, ContentType, PlaceHolderId, ProgramId, StorageId,
};
use ams_results::{Result, ncm};
use ams_sf::{InArray, InBuffer, InStruct, Object, ObjectPool, OutArray, OutBuffer, OutStruct};
use bytemuck::{Pod, Zeroable};

use crate::interface::{IContentManager, IContentMetaDatabase, IContentStorage};
use crate::{
    ContentInfo, ContentManager, ContentMetaAttributes, ContentMetaDatabase, ContentMetaInfo,
    ContentStorage, ListCount, MemoryReport, Path, RightsId,
};

/// Larger transfers reach the storage in pieces of this size, because the file system service
/// cannot use the memory of our client.
const PIECE_SIZE: usize = 0x4_0000;

/// How many entries of a list are copied at once.
const PIECE_COUNT: usize = 0x100;

fn try_entries<T: Zeroable + Clone>(count: usize) -> Result<Vec<T>> {
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(count)
        .map_err(|_| ncm::ALLOCATION_FAILED)?;
    entries.resize(count, T::zeroed());
    Ok(entries)
}

/// Calls a function for every piece of a transfer with its offset in the content, its offset in the
/// memory of the client, and a buffer. An empty transfer has one piece.
fn for_each_piece(
    offset: i64,
    size: usize,
    mut transfer: impl FnMut(i64, usize, &mut [u8]) -> Result,
) -> Result {
    if offset.checked_add_unsigned(size as u64).is_none() {
        // The file refuses this byte with the same error as the whole transfer.
        return transfer(i64::MAX, 0, &mut [0]);
    }
    let mut buffer = try_buffer(size.min(PIECE_SIZE), ncm::ALLOCATION_FAILED)?;
    let mut position = 0;
    loop {
        let length = buffer.len().min(size - position);
        transfer(offset + position as i64, position, &mut buffer[..length])?;
        position += length;
        if position == size {
            return Ok(());
        }
    }
}

/// Fills an array with a function that lists entries from an offset on.
fn list_in_pieces<T: Pod>(
    mut output: OutArray<'_, T>,
    offset: i32,
    mut list: impl FnMut(&mut [T], i32) -> Result<usize>,
) -> Result<i32> {
    let mut entries = try_entries(output.len().min(PIECE_COUNT))?;
    let mut count = 0;
    loop {
        let length = entries.len().min(output.len() - count);
        // More entries than this cannot exist.
        let offset = offset.saturating_add(count as i32);
        let written = list(&mut entries[..length], offset)?;
        for (index, entry) in entries[..written].iter().enumerate() {
            output.set(count + index, entry);
        }
        count += written;
        if written < length || count == output.len() {
            return Ok(count as i32);
        }
    }
}

/// Fills an array with a function that finds at most `total` entries. Returns the number of entries
/// that exist, and how many of them are in the array.
fn list_with_total<T: Pod>(
    mut output: OutArray<'_, T>,
    total: u32,
    list: impl FnOnce(&mut [T]) -> Result<ListCount>,
) -> Result<(i32, i32)> {
    let mut entries = try_entries(output.len().min(total as usize))?;
    let count = list(&mut entries)?;
    output.copy_from(&entries[..count.written]);
    Ok((count.total as i32, count.written as i32))
}

/// Memory for the storages and databases that clients have open. Each of them has a session with the
/// service, so more than there are sessions is not necessary.
#[derive(Debug, Default)]
pub struct ServicePools<const N: usize> {
    storages: ObjectPool<ContentStorageService, N>,
    databases: ObjectPool<ContentMetaDatabaseService, N>,
}

impl<const N: usize> ServicePools<N> {
    pub const fn new() -> Self {
        Self {
            storages: ObjectPool::new(),
            databases: ObjectPool::new(),
        }
    }
}

/// Serves [`IContentManager`].
pub struct ContentManagerService<const N: usize> {
    manager: Arc<dyn ContentManager>,
    pools: &'static ServicePools<N>,
}

impl<const N: usize> ContentManagerService<N> {
    pub fn new(manager: Arc<dyn ContentManager>, pools: &'static ServicePools<N>) -> Self {
        Self { manager, pools }
    }
}

impl<const N: usize> fmt::Debug for ContentManagerService<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContentManagerService")
            .finish_non_exhaustive()
    }
}

impl<const N: usize> IContentManager for ContentManagerService<N> {
    fn create_content_storage(&self, storage_id: StorageId) -> Result {
        self.manager.create_content_storage(storage_id)
    }

    fn create_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.manager.create_content_meta_database(storage_id)
    }

    fn verify_content_storage(&self, storage_id: StorageId) -> Result {
        self.manager.verify_content_storage(storage_id)
    }

    fn verify_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.manager.verify_content_meta_database(storage_id)
    }

    fn open_content_storage(&self, storage_id: StorageId) -> Result<Object<dyn IContentStorage>> {
        let storage = self.manager.open_content_storage(storage_id)?;
        let object = self.pools.storages.insert(ContentStorageService(storage));
        object.ok_or(ncm::ALLOCATION_FAILED)
    }

    fn open_content_meta_database(
        &self,
        storage_id: StorageId,
    ) -> Result<Object<dyn IContentMetaDatabase>> {
        let database = self.manager.open_content_meta_database(storage_id)?;
        let database = ContentMetaDatabaseService(database);
        let object = self.pools.databases.insert(database);
        object.ok_or(ncm::ALLOCATION_FAILED)
    }

    fn close_content_storage_forcibly(&self, storage_id: StorageId) -> Result {
        self.manager.inactivate_content_storage(storage_id)
    }

    fn close_content_meta_database_forcibly(&self, storage_id: StorageId) -> Result {
        self.manager.inactivate_content_meta_database(storage_id)
    }

    fn cleanup_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.manager.cleanup_content_meta_database(storage_id)
    }

    fn activate_content_storage(&self, storage_id: StorageId) -> Result {
        self.manager.activate_content_storage(storage_id)
    }

    fn inactivate_content_storage(&self, storage_id: StorageId) -> Result {
        self.manager.inactivate_content_storage(storage_id)
    }

    fn activate_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.manager.activate_content_meta_database(storage_id)
    }

    fn inactivate_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.manager.inactivate_content_meta_database(storage_id)
    }

    fn invalidate_rights_id_cache(&self) -> Result {
        self.manager.invalidate_rights_id_cache()
    }

    fn memory_report(&self) -> Result<MemoryReport> {
        self.manager.memory_report()
    }

    fn activate_fs_content_storage(&self, storage_id: ContentStorageId) -> Result {
        self.manager.activate_fs_content_storage(storage_id)
    }
}

/// Serves [`IContentStorage`].
struct ContentStorageService(Arc<dyn ContentStorage>);

impl IContentStorage for ContentStorageService {
    fn generate_place_holder_id(&self) -> Result<PlaceHolderId> {
        self.0.generate_place_holder_id()
    }

    fn create_place_holder_deprecated(
        &self,
        content_id: ContentId,
        place_holder_id: PlaceHolderId,
        size: i64,
    ) -> Result {
        self.0
            .create_place_holder(place_holder_id, content_id, size)
    }

    fn create_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        content_id: ContentId,
        size: i64,
    ) -> Result {
        self.0
            .create_place_holder(place_holder_id, content_id, size)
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
        data: InBuffer<'_>,
    ) -> Result {
        for_each_piece(offset, data.len(), |offset, position, buffer| {
            data.skip(position).copy_to(buffer);
            self.0.write_place_holder(place_holder_id, offset, buffer)
        })
    }

    fn register_deprecated(&self, content_id: ContentId, place_holder_id: PlaceHolderId) -> Result {
        self.0.register(place_holder_id, content_id)
    }

    fn register(&self, place_holder_id: PlaceHolderId, content_id: ContentId) -> Result {
        self.0.register(place_holder_id, content_id)
    }

    fn delete(&self, content_id: ContentId) -> Result {
        self.0.delete(content_id)
    }

    fn has(&self, content_id: ContentId) -> Result<bool> {
        self.0.has(content_id)
    }

    fn path(&self, mut path: OutStruct<'_, Path>, content_id: ContentId) -> Result {
        path.write(&self.0.path(content_id)?);
        Ok(())
    }

    fn place_holder_path(
        &self,
        mut path: OutStruct<'_, Path>,
        place_holder_id: PlaceHolderId,
    ) -> Result {
        path.write(&self.0.place_holder_path(place_holder_id)?);
        Ok(())
    }

    fn cleanup_all_place_holder(&self) -> Result {
        self.0.cleanup_all_place_holder()
    }

    fn list_place_holder(&self, mut ids: OutArray<'_, PlaceHolderId>) -> Result<i32> {
        let mut capacity = ids.len().min(PIECE_COUNT);
        loop {
            let mut entries = try_entries(capacity)?;
            match self.0.list_place_holder(&mut entries) {
                Err(ncm::BUFFER_INSUFFICIENT) if capacity < ids.len() => {
                    capacity = ids.len().min(capacity * 2);
                }
                count => {
                    let count = count?;
                    ids.copy_from(&entries[..count]);
                    return Ok(count as i32);
                }
            }
        }
    }

    fn content_count(&self) -> Result<i32> {
        self.0.content_count()
    }

    fn list_content_id(&self, ids: OutArray<'_, ContentId>, offset: i32) -> Result<i32> {
        list_in_pieces(ids, offset, |ids, offset| {
            self.0.list_content_id(ids, offset)
        })
    }

    fn size_from_content_id(&self, content_id: ContentId) -> Result<i64> {
        self.0.size_from_content_id(content_id)
    }

    fn disable_forcibly(&self) -> Result {
        self.0.disable_forcibly()
    }

    fn revert_to_place_holder_deprecated(
        &self,
        old_content_id: ContentId,
        new_content_id: ContentId,
        place_holder_id: PlaceHolderId,
    ) -> Result {
        self.0
            .revert_to_place_holder(place_holder_id, old_content_id, new_content_id)
    }

    fn revert_to_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        old_content_id: ContentId,
        new_content_id: ContentId,
    ) -> Result {
        self.0
            .revert_to_place_holder(place_holder_id, old_content_id, new_content_id)
    }

    fn set_place_holder_size(&self, place_holder_id: PlaceHolderId, size: i64) -> Result {
        self.0.set_place_holder_size(place_holder_id, size)
    }

    fn read_content_id_file(
        &self,
        mut output: OutBuffer<'_>,
        content_id: ContentId,
        offset: i64,
    ) -> Result {
        for_each_piece(offset, output.len(), |offset, position, buffer| {
            self.0.read_content_id_file(buffer, content_id, offset)?;
            output.skip(position).copy_from(buffer);
            Ok(())
        })
    }

    fn rights_id_from_place_holder_id_deprecated(
        &self,
        place_holder_id: PlaceHolderId,
    ) -> Result<ams_fs::RightsId> {
        self.rights_id_from_place_holder_id_deprecated2(place_holder_id)
            .map(|rights_id| rights_id.id)
    }

    fn rights_id_from_place_holder_id_deprecated2(
        &self,
        place_holder_id: PlaceHolderId,
    ) -> Result<RightsId> {
        self.0
            .rights_id_from_place_holder_id(place_holder_id, ContentAttributes::empty())
    }

    fn rights_id_from_place_holder_id(
        &self,
        place_holder_id: PlaceHolderId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        self.0
            .rights_id_from_place_holder_id(place_holder_id, attributes)
    }

    fn rights_id_from_content_id_deprecated(
        &self,
        content_id: ContentId,
    ) -> Result<ams_fs::RightsId> {
        self.rights_id_from_content_id_deprecated2(content_id)
            .map(|rights_id| rights_id.id)
    }

    fn rights_id_from_content_id_deprecated2(&self, content_id: ContentId) -> Result<RightsId> {
        self.0
            .rights_id_from_content_id(content_id, ContentAttributes::empty())
    }

    fn rights_id_from_content_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        self.0.rights_id_from_content_id(content_id, attributes)
    }

    fn write_content_for_debug(
        &self,
        content_id: ContentId,
        offset: i64,
        data: InBuffer<'_>,
    ) -> Result {
        for_each_piece(offset, data.len(), |offset, position, buffer| {
            data.skip(position).copy_to(buffer);
            self.0.write_content_for_debug(content_id, offset, buffer)
        })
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

    fn rights_id_from_place_holder_id_with_cache_deprecated(
        &self,
        cache_content_id: ContentId,
        place_holder_id: PlaceHolderId,
    ) -> Result<RightsId> {
        self.0.rights_id_from_place_holder_id_with_cache(
            place_holder_id,
            cache_content_id,
            ContentAttributes::empty(),
        )
    }

    fn rights_id_from_place_holder_id_with_cache(
        &self,
        place_holder_id: PlaceHolderId,
        cache_content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId> {
        self.0.rights_id_from_place_holder_id_with_cache(
            place_holder_id,
            cache_content_id,
            attributes,
        )
    }

    fn register_path(&self, content_id: ContentId, path: InStruct<'_, Path>) -> Result {
        self.0.register_path(content_id, &path.read())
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

/// Serves [`IContentMetaDatabase`].
struct ContentMetaDatabaseService(Arc<dyn ContentMetaDatabase>);

impl IContentMetaDatabase for ContentMetaDatabaseService {
    fn set(&self, key: ContentMetaKey, value: InBuffer<'_>) -> Result {
        let mut data = try_buffer(value.len(), ncm::ALLOCATION_FAILED)?;
        value.copy_to(&mut data);
        self.0.set(key, &data)
    }

    fn get(&self, key: ContentMetaKey, mut value: OutBuffer<'_>) -> Result<u64> {
        let size = self.0.size(key)?.min(value.len());
        let mut data = try_buffer(size, ncm::ALLOCATION_FAILED)?;
        let size = self.0.get(key, &mut data)?;
        value.copy_from(&data[..size]);
        Ok(size as u64)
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
        infos: OutArray<'_, ContentInfo>,
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<i32> {
        list_in_pieces(infos, offset, |infos, offset| {
            self.0.list_content_info(infos, key, offset)
        })
    }

    fn list(
        &self,
        keys: OutArray<'_, ContentMetaKey>,
        content_type: ContentMetaType,
        application_id: ApplicationId,
        min: u64,
        max: u64,
        install_type: ContentInstallType,
    ) -> Result<(i32, i32)> {
        list_with_total(keys, self.0.count()?, |keys| {
            self.0
                .list(keys, content_type, application_id, min, max, install_type)
        })
    }

    fn latest_content_meta_key(&self, id: u64) -> Result<ContentMetaKey> {
        self.0.latest_content_meta_key(id)
    }

    fn list_application(
        &self,
        keys: OutArray<'_, ApplicationContentMetaKey>,
        content_type: ContentMetaType,
    ) -> Result<(i32, i32)> {
        list_with_total(keys, self.0.count()?, |keys| {
            self.0.list_application(keys, content_type)
        })
    }

    fn has(&self, key: ContentMetaKey) -> Result<bool> {
        self.0.has(key)
    }

    fn has_all(&self, keys: InArray<'_, ContentMetaKey>) -> Result<bool> {
        let mut entries = [ContentMetaKey::zeroed(); 0x20];
        let mut iterator = keys.iter();
        loop {
            let mut count = 0;
            for (entry, key) in entries.iter_mut().zip(&mut iterator) {
                *entry = key;
                count += 1;
            }
            let has_all = self.0.has_all(&entries[..count])?;
            if !has_all || iterator.len() == 0 {
                return Ok(has_all);
            }
        }
    }

    fn size(&self, key: ContentMetaKey) -> Result<u64> {
        self.0.size(key).map(|size| size as u64)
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

    fn lookup_orphan_content(
        &self,
        mut orphaned: OutArray<'_, u8>,
        content_ids: InArray<'_, ContentId>,
    ) -> Result {
        // The database checks the lengths together with everything else.
        let mut ids = try_entries(content_ids.len())?;
        content_ids.copy_to(&mut ids);
        let mut is_orphaned = try_entries(orphaned.len().min(ids.len()))?;
        self.0.lookup_orphan_content(&mut is_orphaned, &ids)?;
        for index in 0..orphaned.len() {
            let is_orphaned = is_orphaned.get(index).copied().unwrap_or(true);
            orphaned.set(index, &u8::from(is_orphaned));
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
        infos: OutArray<'_, ContentMetaInfo>,
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<i32> {
        list_in_pieces(infos, offset, |infos, offset| {
            self.0.list_content_meta_info(infos, key, offset)
        })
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
