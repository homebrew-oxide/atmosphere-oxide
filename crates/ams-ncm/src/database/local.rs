// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_fs::FileSystem;
use ams_kvdb::MemoryKeyValueStore;
use ams_ncm_types::{
    ApplicationContentMetaKey, ApplicationId, ContentId, ContentInstallType, ContentMetaKey,
    ContentMetaPlatform, ContentMetaType, ContentType,
};
use ams_os::{Mutex, target_firmware};
use ams_results::{Error, Result, kvdb, ncm};
use ams_sf::TargetFirmware;

use crate::meta::{
    AddOnContentMetaExtendedHeader, ApplicationMetaExtendedHeader, ContentMetaReader,
    PatchMetaExtendedHeader,
};
use crate::{
    ContentInfo, ContentMetaAttributes, ContentMetaDatabase, ContentMetaHeap, ContentMetaInfo,
    ListCount,
};

/// The content metas of a database.
pub type ContentMetaStore = MemoryKeyValueStore<ContentMetaKey, &'static ContentMetaHeap>;

/// A database for the contents of one storage.
#[doc(alias("ContentMetaDatabaseImpl", "OnMemoryContentMetaDatabaseImpl"))]
pub struct LocalContentMetaDatabase {
    /// There is none after the database was disabled.
    state: Mutex<Option<State>>,
    is_in_memory: bool,
}

struct State {
    store: ContentMetaStore,
    /// The save data that has the file of the store.
    save_data: Option<Arc<dyn FileSystem>>,
}

fn not_found(error: Error) -> Error {
    match error {
        kvdb::KEY_NOT_FOUND => ncm::CONTENT_META_NOT_FOUND,
        error => error,
    }
}

fn read(store: &ContentMetaStore, key: ContentMetaKey) -> Result<ContentMetaReader<'_>> {
    ContentMetaReader::new(store.get(&key).map_err(not_found)?)
}

/// Returns all keys and content metas.
fn read_all(
    store: &ContentMetaStore,
) -> impl Iterator<Item = (ContentMetaKey, Result<ContentMetaReader<'_>>)> {
    store
        .entries()
        .iter()
        .map(|entry| (*entry.key(), ContentMetaReader::new(entry.value())))
}

/// Copies the items after the first `offset` ones.
fn copy_from_offset<T>(
    target: &mut [T],
    items: impl ExactSizeIterator<Item = T>,
    offset: usize,
) -> usize {
    target
        .iter_mut()
        .zip(items.skip(offset))
        .map(|(target, item)| *target = item)
        .count()
}

fn list_offset(offset: i32) -> Result<usize> {
    usize::try_from(offset).map_err(|_| ncm::INVALID_OFFSET)
}

/// Writes as many items as there is room for, and counts all.
struct ListWriter<'a, T> {
    target: &'a mut [T],
    count: ListCount,
}

impl<'a, T> ListWriter<'a, T> {
    fn new(target: &'a mut [T]) -> Self {
        Self {
            target,
            count: ListCount::default(),
        }
    }

    fn push(&mut self, item: T) {
        if let Some(target) = self.target.get_mut(self.count.written) {
            *target = item;
            self.count.written += 1;
        }
        self.count.total += 1;
    }
}

impl LocalContentMetaDatabase {
    /// Makes a database for a store with a file in `save_data`.
    pub const fn new(store: ContentMetaStore, save_data: Arc<dyn FileSystem>) -> Self {
        Self {
            state: Mutex::new(Some(State {
                store,
                save_data: Some(save_data),
            })),
            is_in_memory: false,
        }
    }

    /// Makes a database that [`commit`](ContentMetaDatabase::commit) does not write anywhere.
    pub const fn in_memory(store: ContentMetaStore) -> Self {
        Self {
            state: Mutex::new(Some(State {
                store,
                save_data: None,
            })),
            is_in_memory: true,
        }
    }

    #[doc(alias = "EnsureEnabled")]
    fn with_state<R>(&self, f: impl FnOnce(&mut State) -> Result<R>) -> Result<R> {
        match &mut *self.state.lock() {
            Some(state) => f(state),
            None => Err(ncm::INVALID_CONTENT_META_DATABASE),
        }
    }

    fn with_store<R>(&self, f: impl FnOnce(&mut ContentMetaStore) -> Result<R>) -> Result<R> {
        self.with_state(|state| f(&mut state.store))
    }

    /// Reads the content meta of a key.
    fn with_meta<R>(
        &self,
        key: ContentMetaKey,
        f: impl FnOnce(ContentMetaReader<'_>) -> Result<R>,
    ) -> Result<R> {
        self.with_store(|store| f(read(store, key)?))
    }

    /// Finds a content of the first content meta that has the ID of the key and is not before it.
    #[doc(alias("GetContentInfoImpl", "GetContentIdImpl"))]
    fn find_content(
        &self,
        key: ContentMetaKey,
        find: impl FnOnce(ContentMetaReader<'_>) -> Option<ContentInfo>,
    ) -> Result<ContentInfo> {
        self.with_store(|store| {
            let entry = store
                .entries_from(&key)
                .first()
                .filter(|entry| entry.key().id == key.id)
                .ok_or(ncm::CONTENT_META_NOT_FOUND)?;
            find(ContentMetaReader::new(entry.value())?).ok_or(ncm::CONTENT_NOT_FOUND)
        })
    }
}

fn check_type(key: ContentMetaKey, types: &[ContentMetaType]) -> Result {
    if !types.contains(&key.content_type) {
        return Err(ncm::INVALID_CONTENT_META_KEY);
    }
    Ok(())
}

impl ContentMetaDatabase for LocalContentMetaDatabase {
    fn set(&self, key: ContentMetaKey, value: &[u8]) -> Result {
        self.with_store(|store| store.set(&key, value))
    }

    fn get(&self, key: ContentMetaKey, value: &mut [u8]) -> Result<usize> {
        self.with_store(|store| {
            let stored = store.get(&key).map_err(not_found)?;
            let size = stored.len().min(value.len());
            value[..size].copy_from_slice(&stored[..size]);
            Ok(size)
        })
    }

    fn remove(&self, key: ContentMetaKey) -> Result {
        self.with_store(|store| store.remove(&key).map_err(not_found))
    }

    fn content_id_by_type(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
    ) -> Result<ContentId> {
        self.content_info_by_type(key, content_type)
            .map(|info| info.content_id)
    }

    fn list_content_info(
        &self,
        infos: &mut [ContentInfo],
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<usize> {
        let offset = list_offset(offset)?;
        self.with_meta(key, |meta| {
            Ok(copy_from_offset(infos, meta.contents(), offset))
        })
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
        self.with_store(|store| {
            let mut writer = ListWriter::new(keys);
            for (key, meta) in read_all(store) {
                // Databases in memory leave out both ends.
                let is_in_range = if self.is_in_memory {
                    min < key.id && key.id < max
                } else {
                    min <= key.id && key.id <= max
                };
                if !is_in_range
                    || (content_type != ContentMetaType::UNKNOWN
                        && key.content_type != content_type)
                    || (install_type != ContentInstallType::UNKNOWN
                        && key.install_type != install_type)
                {
                    continue;
                }
                // Contents that belong to no application stay in the list.
                if application_id != ApplicationId::INVALID
                    && meta?
                        .application_id_of(key)
                        .is_some_and(|id| id != application_id)
                {
                    continue;
                }
                writer.push(key);
            }
            Ok(writer.count)
        })
    }

    fn latest_content_meta_key(&self, id: u64) -> Result<ContentMetaKey> {
        self.with_store(|store| {
            store
                .entries_from(&ContentMetaKey::unknown_type(id, 0))
                .iter()
                .map(|entry| *entry.key())
                .take_while(|key| key.id == id)
                .filter(|key| self.is_in_memory || key.install_type == ContentInstallType::FULL)
                .last()
                .ok_or(ncm::CONTENT_META_NOT_FOUND)
        })
    }

    fn list_application(
        &self,
        keys: &mut [ApplicationContentMetaKey],
        content_type: ContentMetaType,
    ) -> Result<ListCount> {
        self.with_store(|store| {
            let mut writer = ListWriter::new(keys);
            for (key, meta) in read_all(store) {
                if content_type != ContentMetaType::UNKNOWN && key.content_type != content_type {
                    continue;
                }
                if let Some(application_id) = meta?.application_id_of(key) {
                    writer.push(ApplicationContentMetaKey {
                        key,
                        application_id,
                    });
                }
            }
            Ok(writer.count)
        })
    }

    fn has(&self, key: ContentMetaKey) -> Result<bool> {
        self.with_store(|store| Ok(store.get(&key).is_ok()))
    }

    fn has_all(&self, keys: &[ContentMetaKey]) -> Result<bool> {
        self.with_store(|store| Ok(keys.iter().all(|key| store.get(key).is_ok())))
    }

    fn size(&self, key: ContentMetaKey) -> Result<usize> {
        self.with_store(|store| store.get(&key).map(<[u8]>::len).map_err(not_found))
    }

    fn required_system_version(&self, key: ContentMetaKey) -> Result<u32> {
        self.with_store(|store| {
            check_type(key, &[ContentMetaType::APPLICATION, ContentMetaType::PATCH])?;
            let meta = read(store, key)?;
            Ok(if key.content_type == ContentMetaType::APPLICATION {
                let header: ApplicationMetaExtendedHeader = meta.extended_header();
                header.required_system_version
            } else {
                let header: PatchMetaExtendedHeader = meta.extended_header();
                header.required_system_version
            })
        })
    }

    fn patch_content_meta_id(&self, key: ContentMetaKey) -> Result<u64> {
        self.with_store(|store| {
            check_type(
                key,
                &[
                    ContentMetaType::APPLICATION,
                    ContentMetaType::ADD_ON_CONTENT,
                ],
            )?;
            let meta = read(store, key)?;
            if key.content_type == ContentMetaType::APPLICATION {
                let header: ApplicationMetaExtendedHeader = meta.extended_header();
                return Ok(header.patch_id.0);
            }
            if usize::from(meta.header().extended_header_size)
                != size_of::<AddOnContentMetaExtendedHeader>()
            {
                return Err(ncm::INVALID_ADD_ON_CONTENT_META_EXTENDED_HEADER);
            }
            let header: AddOnContentMetaExtendedHeader = meta.extended_header();
            Ok(header.data_patch_id.0)
        })
    }

    fn disable_forcibly(&self) -> Result {
        // The memory is needed when the database is opened again.
        *self.state.lock() = None;
        Ok(())
    }

    fn lookup_orphan_content(&self, orphaned: &mut [bool], content_ids: &[ContentId]) -> Result {
        if self.is_in_memory {
            return Err(ncm::INVALID_CONTENT_META_DATABASE);
        }
        self.with_store(|store| {
            if orphaned.len() < content_ids.len() {
                return Err(ncm::BUFFER_INSUFFICIENT);
            }
            orphaned.fill(true);
            for (_, meta) in read_all(store) {
                for info in meta?.contents() {
                    let index = content_ids.iter().position(|id| *id == info.content_id);
                    if let Some(index) = index {
                        orphaned[index] = false;
                    }
                }
            }
            Ok(())
        })
    }

    fn commit(&self) -> Result {
        self.with_state(|state| match &state.save_data {
            Some(save_data) => {
                state.store.save()?;
                save_data.commit()
            }
            None => Ok(()),
        })
    }

    fn has_content(&self, key: ContentMetaKey, content_id: ContentId) -> Result<bool> {
        self.with_meta(key, |meta| Ok(meta.has_content(content_id)))
    }

    fn list_content_meta_info(
        &self,
        infos: &mut [ContentMetaInfo],
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<usize> {
        let offset = list_offset(offset)?;
        self.with_meta(key, |meta| {
            Ok(copy_from_offset(infos, meta.content_metas(), offset))
        })
    }

    fn attributes(&self, key: ContentMetaKey) -> Result<ContentMetaAttributes> {
        self.with_meta(key, |meta| Ok(meta.header().attributes))
    }

    /// Only applications and add-on contents have this version. Other keys fail with
    /// [`INVALID_CONTENT_META_KEY`](ncm::INVALID_CONTENT_META_KEY).
    ///
    /// # Panics
    ///
    /// Panics for applications before 9.0.0.
    fn required_application_version(&self, key: ContentMetaKey) -> Result<u32> {
        self.with_meta(key, |meta| match key.content_type {
            ContentMetaType::ADD_ON_CONTENT => {
                let header: AddOnContentMetaExtendedHeader = meta.extended_header();
                Ok(header.required_application_version)
            }
            ContentMetaType::APPLICATION => {
                assert!(target_firmware() >= TargetFirmware::V9_0_0);
                let header: ApplicationMetaExtendedHeader = meta.extended_header();
                Ok(header.required_application_version)
            }
            _ => Err(ncm::INVALID_CONTENT_META_KEY),
        })
    }

    fn content_id_by_type_and_id_offset(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
        id_offset: u8,
    ) -> Result<ContentId> {
        self.content_info_by_type_and_id_offset(key, content_type, id_offset)
            .map(|info| info.content_id)
    }

    fn count(&self) -> Result<u32> {
        self.with_store(|store| Ok(store.len() as u32))
    }

    fn owner_application_id(&self, key: ContentMetaKey) -> Result<ApplicationId> {
        self.with_store(|store| {
            check_type(
                key,
                &[
                    ContentMetaType::APPLICATION,
                    ContentMetaType::PATCH,
                    ContentMetaType::ADD_ON_CONTENT,
                ],
            )?;
            // An application does not have to be there.
            if key.content_type == ContentMetaType::APPLICATION {
                return Ok(ApplicationId(key.id));
            }
            read(store, key)?
                .application_id_of(key)
                .ok_or(ncm::INVALID_CONTENT_META_KEY)
        })
    }

    fn content_accessibilities(&self, key: ContentMetaKey) -> Result<u8> {
        self.with_store(|store| {
            check_type(key, &[ContentMetaType::ADD_ON_CONTENT])?;
            let header: AddOnContentMetaExtendedHeader = read(store, key)?.extended_header();
            Ok(header.content_accessibilities)
        })
    }

    fn content_info_by_type(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
    ) -> Result<ContentInfo> {
        self.find_content(key, |meta| meta.content_by_type(content_type))
    }

    fn content_info_by_type_and_id_offset(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
        id_offset: u8,
    ) -> Result<ContentInfo> {
        self.find_content(key, |meta| {
            meta.content_by_type_and_id_offset(content_type, id_offset)
        })
    }

    fn platform(&self, key: ContentMetaKey) -> Result<ContentMetaPlatform> {
        self.with_meta(key, |meta| Ok(meta.header().platform))
    }

    fn has_attributes(&self, mask: ContentMetaAttributes) -> Result<ContentMetaAttributes> {
        self.with_store(|store| {
            let mut found = ContentMetaAttributes::empty();
            for (_, meta) in read_all(store) {
                found |= meta?.header().attributes & mask;
                if found == mask {
                    break;
                }
            }
            Ok(found)
        })
    }
}

impl fmt::Debug for LocalContentMetaDatabase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalContentMetaDatabase")
            .field("is_in_memory", &self.is_in_memory)
            .finish_non_exhaustive()
    }
}
