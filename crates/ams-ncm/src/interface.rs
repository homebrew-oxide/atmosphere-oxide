// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The interfaces of the service `ncm`.

use ams_fs::{ContentAttributes, ContentStorageId};
use ams_ncm_types::{
    ApplicationContentMetaKey, ApplicationId, ContentId, ContentInstallType, ContentMetaKey,
    ContentMetaPlatform, ContentMetaType, ContentType, PlaceHolderId, ProgramId, StorageId,
};
use ams_results::Result;
use ams_sf::{InArray, InBuffer, InStruct, Object, OutArray, OutBuffer, OutStruct, interface};

use crate::{ContentInfo, ContentMetaAttributes, ContentMetaInfo, MemoryReport, Path, RightsId};

interface! {
    /// The service, which hands out the storages with contents and the databases about them.
    pub trait IContentManager(0xFDB4_FFE1) => ContentManagerClient {
        [0] fn create_content_storage(&self, storage_id: StorageId) -> Result;
        [1] fn create_content_meta_database(&self, storage_id: StorageId) -> Result;
        [2] fn verify_content_storage(&self, storage_id: StorageId) -> Result;
        [3] fn verify_content_meta_database(&self, storage_id: StorageId) -> Result;
        [4] fn open_content_storage(
            &self,
            storage_id: StorageId,
        ) -> Result<Object<dyn IContentStorage>>;
        [5] fn open_content_meta_database(
            &self,
            storage_id: StorageId,
        ) -> Result<Object<dyn IContentMetaDatabase>>;
        [6, ..=V1_0_0] fn close_content_storage_forcibly(&self, storage_id: StorageId) -> Result;
        [7, ..=V1_0_0] fn close_content_meta_database_forcibly(
            &self,
            storage_id: StorageId,
        ) -> Result;
        [8] fn cleanup_content_meta_database(&self, storage_id: StorageId) -> Result;
        [9, V2_0_0..] fn activate_content_storage(&self, storage_id: StorageId) -> Result;
        [10, V2_0_0..] fn inactivate_content_storage(&self, storage_id: StorageId) -> Result;
        [11, V2_0_0..] fn activate_content_meta_database(&self, storage_id: StorageId) -> Result;
        [12, V2_0_0..] fn inactivate_content_meta_database(&self, storage_id: StorageId) -> Result;
        [13, V9_0_0..] fn invalidate_rights_id_cache(&self) -> Result;
        [14, V10_0_0..] fn memory_report(&self) -> Result<MemoryReport>;
        /// Nintendo has this since 16.0.0. Atmosphere needs it on every version.
        [15] fn activate_fs_content_storage(&self, storage_id: ContentStorageId) -> Result;
    }
}

interface! {
    /// The database about the contents of one storage.
    pub trait IContentMetaDatabase(0x5802_1FEC) => ContentMetaDatabaseClient {
        [0] fn set(&self, key: ContentMetaKey, value: InBuffer<'_>) -> Result;
        /// Returns the size of the value.
        [1] fn get(&self, key: ContentMetaKey, value: OutBuffer<'_>) -> Result<u64>;
        [2] fn remove(&self, key: ContentMetaKey) -> Result;
        [3] fn content_id_by_type(
            &self,
            key: ContentMetaKey,
            content_type: ContentType,
        ) -> Result<ContentId>;
        /// Returns the number of infos.
        [4] fn list_content_info(
            &self,
            infos: OutArray<'_, ContentInfo>,
            key: ContentMetaKey,
            offset: i32,
        ) -> Result<i32>;
        /// Returns the number of keys that match, and how many of them are in `keys`.
        [5] fn list(
            &self,
            keys: OutArray<'_, ContentMetaKey>,
            content_type: ContentMetaType,
            application_id: ApplicationId,
            min: u64,
            max: u64,
            install_type: ContentInstallType,
        ) -> Result<(i32, i32)>;
        [6] fn latest_content_meta_key(&self, id: u64) -> Result<ContentMetaKey>;
        /// Returns the number of keys that match, and how many of them are in `keys`.
        [7] fn list_application(
            &self,
            keys: OutArray<'_, ApplicationContentMetaKey>,
            content_type: ContentMetaType,
        ) -> Result<(i32, i32)>;
        [8] fn has(&self, key: ContentMetaKey) -> Result<bool>;
        [9] fn has_all(&self, keys: InArray<'_, ContentMetaKey>) -> Result<bool>;
        [10] fn size(&self, key: ContentMetaKey) -> Result<u64>;
        [11] fn required_system_version(&self, key: ContentMetaKey) -> Result<u32>;
        [12] fn patch_content_meta_id(&self, key: ContentMetaKey) -> Result<u64>;
        [13] fn disable_forcibly(&self) -> Result;
        /// Writes a one for every content that belongs to nothing in the database.
        [14] fn lookup_orphan_content(
            &self,
            orphaned: OutArray<'_, u8>,
            content_ids: InArray<'_, ContentId>,
        ) -> Result;
        [15] fn commit(&self) -> Result;
        [16] fn has_content(&self, key: ContentMetaKey, content_id: ContentId) -> Result<bool>;
        /// Returns the number of infos.
        [17] fn list_content_meta_info(
            &self,
            infos: OutArray<'_, ContentMetaInfo>,
            key: ContentMetaKey,
            offset: i32,
        ) -> Result<i32>;
        [18] fn attributes(&self, key: ContentMetaKey) -> Result<ContentMetaAttributes>;
        [19, V2_0_0..] fn required_application_version(&self, key: ContentMetaKey) -> Result<u32>;
        [20, V5_0_0..] fn content_id_by_type_and_id_offset(
            &self,
            key: ContentMetaKey,
            content_type: ContentType,
            id_offset: u8,
        ) -> Result<ContentId>;
        [21, V10_0_0..] fn count(&self) -> Result<u32>;
        [22, V10_0_0..] fn owner_application_id(&self, key: ContentMetaKey)
            -> Result<ApplicationId>;
        [23, V15_0_0..] fn content_accessibilities(&self, key: ContentMetaKey) -> Result<u8>;
        [24, V15_0_0..] fn content_info_by_type(
            &self,
            key: ContentMetaKey,
            content_type: ContentType,
        ) -> Result<ContentInfo>;
        [25, V15_0_0..] fn content_info_by_type_and_id_offset(
            &self,
            key: ContentMetaKey,
            content_type: ContentType,
            id_offset: u8,
        ) -> Result<ContentInfo>;
        [26, V17_0_0..] fn platform(&self, key: ContentMetaKey) -> Result<ContentMetaPlatform>;
        /// Returns the attributes in `mask` that anything in the database has.
        [27, V20_0_0..] fn has_attributes(
            &self,
            mask: ContentMetaAttributes,
        ) -> Result<ContentMetaAttributes>;
    }
}

interface! {
    /// A storage with contents, and with placeholders for contents that are not complete yet.
    ///
    /// The commands `*_deprecated` have the same effect as those without the suffix. With 16.0.0 the
    /// order of the arguments changed.
    pub trait IContentStorage(0xFEAE_3DD1) => ContentStorageClient {
        [0] fn generate_place_holder_id(&self) -> Result<PlaceHolderId>;
        #[doc(alias = "CreatePlaceHolder_AtmosphereAlignmentFix")]
        [1, ..=V15_0_1] fn create_place_holder_deprecated(
            &self,
            content_id: ContentId,
            place_holder_id: PlaceHolderId,
            size: i64,
        ) -> Result;
        [1, V16_0_0..] fn create_place_holder(
            &self,
            place_holder_id: PlaceHolderId,
            content_id: ContentId,
            size: i64,
        ) -> Result;
        [2] fn delete_place_holder(&self, place_holder_id: PlaceHolderId) -> Result;
        [3] fn has_place_holder(&self, place_holder_id: PlaceHolderId) -> Result<bool>;
        [4] fn write_place_holder(
            &self,
            place_holder_id: PlaceHolderId,
            offset: i64,
            data: InBuffer<'_>,
        ) -> Result;
        #[doc(alias = "Register_AtmosphereAlignmentFix")]
        [5, ..=V15_0_1] fn register_deprecated(
            &self,
            content_id: ContentId,
            place_holder_id: PlaceHolderId,
        ) -> Result;
        [5, V16_0_0..] fn register(
            &self,
            place_holder_id: PlaceHolderId,
            content_id: ContentId,
        ) -> Result;
        [6] fn delete(&self, content_id: ContentId) -> Result;
        [7] fn has(&self, content_id: ContentId) -> Result<bool>;
        [8] fn path(&self, path: OutStruct<'_, Path>, content_id: ContentId) -> Result;
        [9] fn place_holder_path(
            &self,
            path: OutStruct<'_, Path>,
            place_holder_id: PlaceHolderId,
        ) -> Result;
        [10] fn cleanup_all_place_holder(&self) -> Result;
        /// Returns the number of placeholders.
        [11] fn list_place_holder(&self, ids: OutArray<'_, PlaceHolderId>) -> Result<i32>;
        [12] fn content_count(&self) -> Result<i32>;
        /// Skips `offset` contents, and returns how many come after them.
        [13] fn list_content_id(&self, ids: OutArray<'_, ContentId>, offset: i32) -> Result<i32>;
        [14] fn size_from_content_id(&self, content_id: ContentId) -> Result<i64>;
        [15] fn disable_forcibly(&self) -> Result;
        #[doc(alias = "RevertToPlaceHolder_AtmosphereAlignmentFix")]
        [16, V2_0_0..=V15_0_1] fn revert_to_place_holder_deprecated(
            &self,
            old_content_id: ContentId,
            new_content_id: ContentId,
            place_holder_id: PlaceHolderId,
        ) -> Result;
        [16, V16_0_0..] fn revert_to_place_holder(
            &self,
            place_holder_id: PlaceHolderId,
            old_content_id: ContentId,
            new_content_id: ContentId,
        ) -> Result;
        [17, V2_0_0..] fn set_place_holder_size(
            &self,
            place_holder_id: PlaceHolderId,
            size: i64,
        ) -> Result;
        [18, V2_0_0..] fn read_content_id_file(
            &self,
            buffer: OutBuffer<'_>,
            content_id: ContentId,
            offset: i64,
        ) -> Result;
        [19, V2_0_0..=V2_3_0] fn rights_id_from_place_holder_id_deprecated(
            &self,
            place_holder_id: PlaceHolderId,
        ) -> Result<ams_fs::RightsId>;
        [19, V3_0_0..=V15_0_1] fn rights_id_from_place_holder_id_deprecated2(
            &self,
            place_holder_id: PlaceHolderId,
        ) -> Result<RightsId>;
        [19, V16_0_0..] fn rights_id_from_place_holder_id(
            &self,
            place_holder_id: PlaceHolderId,
            attributes: ContentAttributes,
        ) -> Result<RightsId>;
        [20, V2_0_0..=V2_3_0] fn rights_id_from_content_id_deprecated(
            &self,
            content_id: ContentId,
        ) -> Result<ams_fs::RightsId>;
        [20, V3_0_0..=V15_0_1] fn rights_id_from_content_id_deprecated2(
            &self,
            content_id: ContentId,
        ) -> Result<RightsId>;
        [20, V16_0_0..] fn rights_id_from_content_id(
            &self,
            content_id: ContentId,
            attributes: ContentAttributes,
        ) -> Result<RightsId>;
        [21, V2_0_0..] fn write_content_for_debug(
            &self,
            content_id: ContentId,
            offset: i64,
            data: InBuffer<'_>,
        ) -> Result;
        [22, V2_0_0..] fn free_space_size(&self) -> Result<i64>;
        [23, V2_0_0..] fn total_space_size(&self) -> Result<i64>;
        [24, V3_0_0..] fn flush_place_holder(&self) -> Result;
        [25, V4_0_0..] fn size_from_place_holder_id(
            &self,
            place_holder_id: PlaceHolderId,
        ) -> Result<i64>;
        [26, V4_0_0..] fn repair_invalid_file_attribute(&self) -> Result;
        [27, V8_0_0..=V15_0_1] fn rights_id_from_place_holder_id_with_cache_deprecated(
            &self,
            cache_content_id: ContentId,
            place_holder_id: PlaceHolderId,
        ) -> Result<RightsId>;
        /// Remembers the result for the content that the placeholder becomes.
        [27, V16_0_0..] fn rights_id_from_place_holder_id_with_cache(
            &self,
            place_holder_id: PlaceHolderId,
            cache_content_id: ContentId,
            attributes: ContentAttributes,
        ) -> Result<RightsId>;
        [28, V13_0_0..] fn register_path(
            &self,
            content_id: ContentId,
            path: InStruct<'_, Path>,
        ) -> Result;
        [29, V13_0_0..] fn clear_registered_path(&self) -> Result;
        [30, V17_0_0..] fn program_id(
            &self,
            content_id: ContentId,
            attributes: ContentAttributes,
        ) -> Result<ProgramId>;
    }
}
