// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_ncm_types::{
    ApplicationContentMetaKey, ApplicationId, ContentId, ContentInstallType, ContentMetaKey,
    ContentMetaPlatform, ContentMetaType, ContentType,
};
use ams_os::Mutex;
use ams_results::{Result, ncm};

use crate::integrated_list::IntegratedList;
use crate::{ContentInfo, ContentMetaAttributes, ContentMetaDatabase, ContentMetaInfo, ListCount};

type Databases = IntegratedList<dyn ContentMetaDatabase>;

struct State {
    databases: Databases,
    is_disabled: bool,
}

/// Several databases that look like one. It cannot be changed.
#[doc(alias = "IntegratedContentMetaDatabaseImpl")]
pub struct IntegratedContentMetaDatabase(Mutex<State>);

impl IntegratedContentMetaDatabase {
    pub const fn new() -> Self {
        Self(Mutex::new(State {
            databases: IntegratedList::new(),
            is_disabled: false,
        }))
    }

    /// Adds a database, or replaces the one with the same number. Lower numbers come first.
    pub fn add(&self, number: u8, database: Arc<dyn ContentMetaDatabase>) {
        self.0.lock().databases.add(number, database);
    }

    #[doc(alias = "EnsureEnabled")]
    fn with_databases<R>(&self, f: impl FnOnce(&Databases) -> Result<R>) -> Result<R> {
        let state = self.0.lock();
        if state.is_disabled {
            return Err(ncm::INVALID_CONTENT_META_DATABASE);
        }
        f(&state.databases)
    }

    /// Returns the first success, or the last error.
    fn find<R>(&self, mut f: impl FnMut(&dyn ContentMetaDatabase) -> Result<R>) -> Result<R> {
        self.with_databases(|databases| {
            databases.try_each(ncm::CONTENT_META_NOT_FOUND, |database| f(database))
        })
    }

    /// Like [`find`](Self::find) for the databases that have a key.
    fn find_key<R>(
        &self,
        key: ContentMetaKey,
        mut f: impl FnMut(&dyn ContentMetaDatabase) -> Result<R>,
    ) -> Result<R> {
        self.find(|database| {
            if !database.has(key)? {
                return Err(ncm::CONTENT_META_NOT_FOUND);
            }
            f(database)
        })
    }

    /// Fills a slice with the lists of all databases.
    fn list_all_databases<T>(
        &self,
        target: &mut [T],
        mut list: impl FnMut(&dyn ContentMetaDatabase, &mut [T]) -> Result<ListCount>,
    ) -> Result<ListCount> {
        self.with_databases(|databases| {
            let mut count = ListCount::default();
            for database in databases.iter() {
                let next = list(database, &mut target[count.written..])?;
                count.written += next.written;
                count.total += next.total;
            }
            Ok(count)
        })
    }
}

impl Default for IntegratedContentMetaDatabase {
    fn default() -> Self {
        Self::new()
    }
}

/// Implements functions that ask one database after the other.
macro_rules! ask_each {
    ($(fn $name:ident($($argument:ident: $type:ty),+) -> $result:ty;)+) => {$(
        fn $name(&self, $($argument: $type),+) -> Result<$result> {
            self.find(|database| database.$name($($argument),+))
        }
    )+};
}

impl ContentMetaDatabase for IntegratedContentMetaDatabase {
    ask_each! {
        fn get(key: ContentMetaKey, value: &mut [u8]) -> usize;
        fn content_id_by_type(key: ContentMetaKey, content_type: ContentType) -> ContentId;
        fn latest_content_meta_key(id: u64) -> ContentMetaKey;
        fn size(key: ContentMetaKey) -> usize;
        fn required_system_version(key: ContentMetaKey) -> u32;
        fn patch_content_meta_id(key: ContentMetaKey) -> u64;
        fn attributes(key: ContentMetaKey) -> ContentMetaAttributes;
        fn required_application_version(key: ContentMetaKey) -> u32;
        fn content_id_by_type_and_id_offset(
            key: ContentMetaKey,
            content_type: ContentType,
            id_offset: u8
        ) -> ContentId;
        fn owner_application_id(key: ContentMetaKey) -> ApplicationId;
        fn content_accessibilities(key: ContentMetaKey) -> u8;
        fn content_info_by_type(key: ContentMetaKey, content_type: ContentType) -> ContentInfo;
        fn content_info_by_type_and_id_offset(
            key: ContentMetaKey,
            content_type: ContentType,
            id_offset: u8
        ) -> ContentInfo;
        fn platform(key: ContentMetaKey) -> ContentMetaPlatform;
    }

    fn set(&self, _: ContentMetaKey, _: &[u8]) -> Result {
        Err(ncm::INVALID_OPERATION)
    }

    fn remove(&self, _: ContentMetaKey) -> Result {
        Err(ncm::INVALID_OPERATION)
    }

    fn list_content_info(
        &self,
        infos: &mut [ContentInfo],
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<usize> {
        self.find_key(key, |database| {
            database.list_content_info(infos, key, offset)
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
        self.list_all_databases(keys, |database, keys| {
            database.list(keys, content_type, application_id, min, max, install_type)
        })
    }

    fn list_application(
        &self,
        keys: &mut [ApplicationContentMetaKey],
        content_type: ContentMetaType,
    ) -> Result<ListCount> {
        self.list_all_databases(keys, |database, keys| {
            database.list_application(keys, content_type)
        })
    }

    /// Fails with [`CONTENT_META_NOT_FOUND`](ncm::CONTENT_META_NOT_FOUND) if no database has the
    /// key.
    fn has(&self, key: ContentMetaKey) -> Result<bool> {
        self.with_databases(|databases| {
            if databases.is_empty() {
                return Ok(false);
            }
            databases.try_each(ncm::CONTENT_META_NOT_FOUND, |database| {
                if !database.has(key)? {
                    return Err(ncm::CONTENT_META_NOT_FOUND);
                }
                Ok(true)
            })
        })
    }

    /// See [`has`](ContentMetaDatabase::has).
    fn has_all(&self, keys: &[ContentMetaKey]) -> Result<bool> {
        self.with_databases(|_| Ok(()))?;
        for key in keys {
            if !self.has(*key)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn disable_forcibly(&self) -> Result {
        self.0.lock().is_disabled = true;
        Ok(())
    }

    fn lookup_orphan_content(&self, _: &mut [bool], _: &[ContentId]) -> Result {
        Err(ncm::INVALID_OPERATION)
    }

    fn commit(&self) -> Result {
        Err(ncm::INVALID_OPERATION)
    }

    fn has_content(&self, key: ContentMetaKey, content_id: ContentId) -> Result<bool> {
        self.find_key(key, |database| database.has_content(key, content_id))
    }

    fn list_content_meta_info(
        &self,
        infos: &mut [ContentMetaInfo],
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<usize> {
        self.find_key(key, |database| {
            database.list_content_meta_info(infos, key, offset)
        })
    }

    fn count(&self) -> Result<u32> {
        self.with_databases(|databases| databases.iter().map(ContentMetaDatabase::count).sum())
    }

    fn has_attributes(&self, mask: ContentMetaAttributes) -> Result<ContentMetaAttributes> {
        self.with_databases(|databases| {
            let mut found = ContentMetaAttributes::empty();
            for database in databases.iter() {
                found |= database.has_attributes(mask)?;
            }
            Ok(found)
        })
    }
}

impl fmt::Debug for IntegratedContentMetaDatabase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IntegratedContentMetaDatabase")
            .finish_non_exhaustive()
    }
}
