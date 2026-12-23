// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;

use ams_fs::{ContentAttributes, ContentStorageId};
use ams_ncm_types::{
    ApplicationContentMetaKey, ApplicationId, ContentId, ContentInstallType, ContentMetaKey,
    ContentMetaPlatform, ContentMetaType, ContentType, DataId, DataPatchId, PatchId, PlaceHolderId,
    ProgramId, StorageId,
};
use ams_results::Result;

use crate::{ContentInfo, ContentMetaAttributes, ContentMetaInfo, MemoryReport, Path, RightsId};

/// A storage with contents, and with placeholders for contents that are not complete yet.
///
/// Functions that fill a slice return how many entries they wrote.
pub trait ContentStorage: Send + Sync {
    fn generate_place_holder_id(&self) -> Result<PlaceHolderId>;

    /// Creates a file for a content. `content_id` is what it becomes later.
    fn create_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        content_id: ContentId,
        size: i64,
    ) -> Result;

    fn delete_place_holder(&self, place_holder_id: PlaceHolderId) -> Result;

    fn has_place_holder(&self, place_holder_id: PlaceHolderId) -> Result<bool>;

    fn write_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        offset: i64,
        data: &[u8],
    ) -> Result;

    /// Turns a placeholder into a content.
    fn register(&self, place_holder_id: PlaceHolderId, content_id: ContentId) -> Result;

    fn delete(&self, content_id: ContentId) -> Result;

    fn has(&self, content_id: ContentId) -> Result<bool>;

    /// Returns a path that the file system service can open.
    fn path(&self, content_id: ContentId) -> Result<Path>;

    /// Returns a path that the file system service can open.
    fn place_holder_path(&self, place_holder_id: PlaceHolderId) -> Result<Path>;

    fn cleanup_all_place_holder(&self) -> Result;

    fn list_place_holder(&self, ids: &mut [PlaceHolderId]) -> Result<usize>;

    fn content_count(&self) -> Result<i32>;

    /// Skips `offset` contents, and writes the IDs of those after them.
    fn list_content_id(&self, ids: &mut [ContentId], offset: i32) -> Result<usize>;

    fn size_from_content_id(&self, content_id: ContentId) -> Result<i64>;

    /// Closes everything. All later requests fail.
    fn disable_forcibly(&self) -> Result;

    /// Turns a content into a placeholder for another content.
    fn revert_to_place_holder(
        &self,
        place_holder_id: PlaceHolderId,
        old_content_id: ContentId,
        new_content_id: ContentId,
    ) -> Result;

    fn set_place_holder_size(&self, place_holder_id: PlaceHolderId, size: i64) -> Result;

    fn read_content_id_file(&self, buffer: &mut [u8], content_id: ContentId, offset: i64)
    -> Result;

    fn rights_id_from_place_holder_id(
        &self,
        place_holder_id: PlaceHolderId,
        attributes: ContentAttributes,
    ) -> Result<RightsId>;

    fn rights_id_from_content_id(
        &self,
        content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId>;

    /// Changes a content. Only consoles for development can do that.
    fn write_content_for_debug(&self, content_id: ContentId, offset: i64, data: &[u8]) -> Result;

    fn free_space_size(&self) -> Result<i64>;

    fn total_space_size(&self) -> Result<i64>;

    fn flush_place_holder(&self) -> Result;

    fn size_from_place_holder_id(&self, place_holder_id: PlaceHolderId) -> Result<i64>;

    /// Marks directories that are large files in pieces.
    fn repair_invalid_file_attribute(&self) -> Result;

    /// Remembers the result for the content that the placeholder becomes.
    fn rights_id_from_place_holder_id_with_cache(
        &self,
        place_holder_id: PlaceHolderId,
        cache_content_id: ContentId,
        attributes: ContentAttributes,
    ) -> Result<RightsId>;

    /// Sets the path of a content that is on a computer.
    fn register_path(&self, content_id: ContentId, path: &Path) -> Result;

    fn clear_registered_path(&self) -> Result;

    fn program_id(&self, content_id: ContentId, attributes: ContentAttributes)
    -> Result<ProgramId>;
}

/// How many entries match, and how many of them are in the output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListCount {
    pub written: usize,
    pub total: usize,
}

macro_rules! getters {
    ($($id_type:ident, $content_type:ident: $id:ident $info:ident $latest_id:ident $latest_info:ident;)+) => {$(
        fn $id(&self, id: $id_type, version: u32) -> Result<ContentId> {
            let key = ContentMetaKey::unknown_type(id.0, version);
            self.content_id_by_type(key, ContentType::$content_type)
        }

        fn $info(&self, id: $id_type, version: u32) -> Result<ContentInfo> {
            let key = ContentMetaKey::unknown_type(id.0, version);
            self.content_info_by_type(key, ContentType::$content_type)
        }

        fn $latest_id(&self, id: $id_type) -> Result<ContentId> {
            let key = self.latest_content_meta_key(id.0)?;
            self.content_id_by_type(key, ContentType::$content_type)
        }

        fn $latest_info(&self, id: $id_type) -> Result<ContentInfo> {
            let key = self.latest_content_meta_key(id.0)?;
            self.content_info_by_type(key, ContentType::$content_type)
        }
    )+};
}

/// The database about the contents of one storage. Its values are content metas.
///
/// Functions that fill a slice return how many entries they wrote.
pub trait ContentMetaDatabase: Send + Sync {
    fn set(&self, key: ContentMetaKey, value: &[u8]) -> Result;

    /// Returns the size of the value.
    fn get(&self, key: ContentMetaKey, value: &mut [u8]) -> Result<usize>;

    fn remove(&self, key: ContentMetaKey) -> Result;

    fn content_id_by_type(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
    ) -> Result<ContentId>;

    fn list_content_info(
        &self,
        infos: &mut [ContentInfo],
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<usize>;

    /// Lists the keys that match all arguments. `UNKNOWN` and `INVALID` match everything.
    fn list(
        &self,
        keys: &mut [ContentMetaKey],
        content_type: ContentMetaType,
        application_id: ApplicationId,
        min: u64,
        max: u64,
        install_type: ContentInstallType,
    ) -> Result<ListCount>;

    fn latest_content_meta_key(&self, id: u64) -> Result<ContentMetaKey>;

    fn list_application(
        &self,
        keys: &mut [ApplicationContentMetaKey],
        content_type: ContentMetaType,
    ) -> Result<ListCount>;

    fn has(&self, key: ContentMetaKey) -> Result<bool>;

    fn has_all(&self, keys: &[ContentMetaKey]) -> Result<bool>;

    fn size(&self, key: ContentMetaKey) -> Result<usize>;

    fn required_system_version(&self, key: ContentMetaKey) -> Result<u32>;

    fn patch_content_meta_id(&self, key: ContentMetaKey) -> Result<u64>;

    /// Forgets everything. All later requests fail.
    fn disable_forcibly(&self) -> Result;

    /// Sets the entry of every content that belongs to nothing in the database, and clears the
    /// others. Both slices need the same length.
    fn lookup_orphan_content(&self, orphaned: &mut [bool], content_ids: &[ContentId]) -> Result;

    /// Makes all changes permanent.
    fn commit(&self) -> Result;

    fn has_content(&self, key: ContentMetaKey, content_id: ContentId) -> Result<bool>;

    fn list_content_meta_info(
        &self,
        infos: &mut [ContentMetaInfo],
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<usize>;

    fn attributes(&self, key: ContentMetaKey) -> Result<ContentMetaAttributes>;

    fn required_application_version(&self, key: ContentMetaKey) -> Result<u32>;

    fn content_id_by_type_and_id_offset(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
        id_offset: u8,
    ) -> Result<ContentId>;

    fn count(&self) -> Result<u32>;

    fn owner_application_id(&self, key: ContentMetaKey) -> Result<ApplicationId>;

    fn content_accessibilities(&self, key: ContentMetaKey) -> Result<u8>;

    fn content_info_by_type(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
    ) -> Result<ContentInfo>;

    fn content_info_by_type_and_id_offset(
        &self,
        key: ContentMetaKey,
        content_type: ContentType,
        id_offset: u8,
    ) -> Result<ContentInfo>;

    fn platform(&self, key: ContentMetaKey) -> Result<ContentMetaPlatform>;

    /// Returns the attributes in `mask` that anything in the database has.
    fn has_attributes(&self, mask: ContentMetaAttributes) -> Result<ContentMetaAttributes>;

    /// Lists the keys of everything that is installed completely.
    #[doc(alias = "ListContentMeta")]
    fn list_all(&self, keys: &mut [ContentMetaKey]) -> Result<ListCount> {
        self.list(
            keys,
            ContentMetaType::UNKNOWN,
            ApplicationId::INVALID,
            0,
            u64::MAX,
            ContentInstallType::FULL,
        )
    }

    fn patch_id(&self, key: ContentMetaKey) -> Result<PatchId> {
        self.patch_content_meta_id(key).map(PatchId)
    }

    fn data_patch_id(&self, key: ContentMetaKey) -> Result<DataPatchId> {
        self.patch_content_meta_id(key).map(DataPatchId)
    }

    getters! {
        ProgramId, PROGRAM: program program_info latest_program latest_program_info;
        DataId, DATA: data data_info latest_data latest_data_info;
        ApplicationId, CONTROL: control control_info latest_control latest_control_info;
        ApplicationId, HTML_DOCUMENT:
            html_document html_document_info latest_html_document latest_html_document_info;
        ApplicationId, LEGAL_INFORMATION:
            legal_information legal_information_info
            latest_legal_information latest_legal_information_info;
    }
}

/// Hands out storages and databases. Programs use [`RemoteContentManager`], and the service has the
/// implementation behind it.
///
/// [`RemoteContentManager`]: crate::RemoteContentManager
pub trait ContentManager: Send + Sync {
    fn create_content_storage(&self, storage_id: StorageId) -> Result;

    fn create_content_meta_database(&self, storage_id: StorageId) -> Result;

    fn verify_content_storage(&self, storage_id: StorageId) -> Result;

    fn verify_content_meta_database(&self, storage_id: StorageId) -> Result;

    fn open_content_storage(&self, storage_id: StorageId) -> Result<Arc<dyn ContentStorage>>;

    fn open_content_meta_database(
        &self,
        storage_id: StorageId,
    ) -> Result<Arc<dyn ContentMetaDatabase>>;

    /// Deletes the save data of a database.
    fn cleanup_content_meta_database(&self, storage_id: StorageId) -> Result;

    fn activate_content_storage(&self, storage_id: StorageId) -> Result;

    fn inactivate_content_storage(&self, storage_id: StorageId) -> Result;

    fn activate_content_meta_database(&self, storage_id: StorageId) -> Result;

    fn inactivate_content_meta_database(&self, storage_id: StorageId) -> Result;

    fn invalidate_rights_id_cache(&self) -> Result;

    fn memory_report(&self) -> Result<MemoryReport>;

    /// Activates the part of the system storage that is on one partition.
    fn activate_fs_content_storage(&self, storage_id: ContentStorageId) -> Result;
}
