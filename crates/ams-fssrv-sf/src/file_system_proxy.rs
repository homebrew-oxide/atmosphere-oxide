// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::{
    AccessLogMode, BisPartitionId, ContentAttributes, ContentStorageId, EncryptionSeed,
    FileSystemProxyErrorInfo, FileSystemProxyType, GameCardHandle, GameCardPartition, HashSalt,
    ImageDirectoryId, MemoryReportInfo, MountHostOption, RightsId, SaveDataAttribute,
    SaveDataCreationInfo, SaveDataMetaInfo, SaveDataSpaceId,
};
use ams_ncm_types::{DataId, ProgramId, StorageId};
use ams_sf::{ClientProcessId, InBuffer, InStruct, Object, OutBuffer, Result, interface};

use crate::{IDeviceOperator, IEventNotifier, IFileSystem, IStorage, Path};

interface! {
    /// The service `fsp-srv`, which opens everything that has files.
    ///
    /// Upstream has names for some commands without arguments that no program uses. Commands that
    /// upstream only mentions in comments are not here.
    pub trait IFileSystemProxy(0x7DF3_4ED2) => FileSystemProxyClient {
        [0, ..=V1_0_0] fn open_file_system(
            &self,
            path: InStruct<'_, Path>,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        /// Must be the first request.
        [1] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [2] fn open_data_file_system_by_current_process(&self) -> Result<Object<dyn IFileSystem>>;
        [7, V2_0_0..] fn open_file_system_with_patch(
            &self,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        /// Upstream has no upper version here, although the ID gets another meaning in 16.0.0.
        [8, V2_0_0..=V15_0_1] fn open_file_system_with_id_obsolete(
            &self,
            path: InStruct<'_, Path>,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        [9, V3_0_0..] fn open_data_file_system_by_program_id(&self, program_id: ProgramId)
            -> Result<Object<dyn IFileSystem>>;
        [8, V16_0_0..] fn open_file_system_with_id(
            &self,
            path: InStruct<'_, Path>,
            attributes: ContentAttributes,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        [11] fn open_bis_file_system(&self, path: InStruct<'_, Path>, id: BisPartitionId)
            -> Result<Object<dyn IFileSystem>>;
        [12] fn open_bis_storage(&self, id: BisPartitionId) -> Result<Object<dyn IStorage>>;
        [13] fn invalidate_bis_cache(&self) -> Result;
        [17] fn open_host_file_system(&self, path: InStruct<'_, Path>)
            -> Result<Object<dyn IFileSystem>>;
        [18] fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>>;
        [19, V2_0_0..] fn format_sd_card_file_system(&self) -> Result;
        [21] fn delete_save_data_file_system(&self, save_data_id: u64) -> Result;
        [22] fn create_save_data_file_system(
            &self,
            attribute: SaveDataAttribute,
            creation_info: SaveDataCreationInfo,
            meta_info: SaveDataMetaInfo,
        ) -> Result;
        [23] fn create_save_data_file_system_by_system_save_data_id(
            &self,
            attribute: SaveDataAttribute,
            creation_info: SaveDataCreationInfo,
        ) -> Result;
        /// The buffer has the IDs of the save data.
        [24] fn register_save_data_file_system_atomic_deletion(&self, save_data_ids: InBuffer<'_>)
            -> Result;
        [25, V2_0_0..] fn delete_save_data_file_system_by_save_data_space_id(
            &self,
            indexer_space_id: SaveDataSpaceId,
            save_data_id: u64,
        ) -> Result;
        [26, V2_0_0..] fn format_sd_card_dry_run(&self) -> Result;
        [27, V2_0_0..] fn is_ex_fat_supported(&self) -> Result<bool>;
        [28, V4_0_0..] fn delete_save_data_file_system_by_save_data_attribute(
            &self,
            space_id: SaveDataSpaceId,
            attribute: SaveDataAttribute,
        ) -> Result;
        [30] fn open_game_card_storage(&self, handle: GameCardHandle, partition: GameCardPartition)
            -> Result<Object<dyn IStorage>>;
        [31] fn open_game_card_file_system(
            &self,
            handle: GameCardHandle,
            partition: GameCardPartition,
        ) -> Result<Object<dyn IFileSystem>>;
        [32, V3_0_0..] fn extend_save_data_file_system(
            &self,
            space_id: SaveDataSpaceId,
            save_data_id: u64,
            available_size: i64,
            journal_size: i64,
        ) -> Result;
        [33, V5_0_0..] fn delete_cache_storage(&self, index: u16) -> Result;
        /// Returns the size of the data and the size of the journal.
        #[doc(alias = "GetCacheStorageSize")]
        [34, V5_0_0..] fn cache_storage_size(&self, index: u16) -> Result<(i64, i64)>;
        [35, V6_0_0..] fn create_save_data_file_system_with_hash_salt(
            &self,
            attribute: SaveDataAttribute,
            creation_info: SaveDataCreationInfo,
            meta_info: SaveDataMetaInfo,
            salt: HashSalt,
        ) -> Result;
        [36, V9_0_0..] fn open_host_file_system_with_option(
            &self,
            path: InStruct<'_, Path>,
            option: MountHostOption,
        ) -> Result<Object<dyn IFileSystem>>;
        [51] fn open_save_data_file_system(
            &self,
            space_id: SaveDataSpaceId,
            attribute: SaveDataAttribute,
        ) -> Result<Object<dyn IFileSystem>>;
        [52] fn open_save_data_file_system_by_system_save_data_id(
            &self,
            space_id: SaveDataSpaceId,
            attribute: SaveDataAttribute,
        ) -> Result<Object<dyn IFileSystem>>;
        [53, V2_0_0..] fn open_read_only_save_data_file_system(
            &self,
            space_id: SaveDataSpaceId,
            attribute: SaveDataAttribute,
        ) -> Result<Object<dyn IFileSystem>>;
        [57, V3_0_0..] fn read_save_data_file_system_extra_data_by_save_data_space_id(
            &self,
            buffer: OutBuffer<'_>,
            space_id: SaveDataSpaceId,
            save_data_id: u64,
        ) -> Result;
        [58] fn read_save_data_file_system_extra_data(
            &self,
            buffer: OutBuffer<'_>,
            save_data_id: u64,
        ) -> Result;
        [59, V2_0_0..] fn write_save_data_file_system_extra_data(
            &self,
            save_data_id: u64,
            space_id: SaveDataSpaceId,
            buffer: InBuffer<'_>,
        ) -> Result;
        [100] fn open_image_directory_file_system(&self, id: ImageDirectoryId)
            -> Result<Object<dyn IFileSystem>>;
        [110] fn open_content_storage_file_system(&self, id: ContentStorageId)
            -> Result<Object<dyn IFileSystem>>;
        [200] fn open_data_storage_by_current_process(&self) -> Result<Object<dyn IStorage>>;
        [201, V3_0_0..] fn open_data_storage_by_program_id(&self, program_id: ProgramId)
            -> Result<Object<dyn IStorage>>;
        [202] fn open_data_storage_by_data_id(&self, data_id: DataId, storage_id: StorageId)
            -> Result<Object<dyn IStorage>>;
        [203] fn open_patch_data_storage_by_current_process(&self) -> Result<Object<dyn IStorage>>;
        [204, V7_0_0..] fn open_data_file_system_with_program_index(&self, index: u8)
            -> Result<Object<dyn IFileSystem>>;
        [205, V7_0_0..] fn open_data_storage_with_program_index(&self, index: u8)
            -> Result<Object<dyn IStorage>>;
        [206, V13_0_0..=V15_0_1] fn open_data_storage_by_path_obsolete(
            &self,
            path: InStruct<'_, Path>,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IStorage>>;
        [206, V16_0_0..] fn open_data_storage_by_path(
            &self,
            path: InStruct<'_, Path>,
            attributes: ContentAttributes,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IStorage>>;
        [400] fn open_device_operator(&self) -> Result<Object<dyn IDeviceOperator>>;
        [500] fn open_sd_card_detection_event_notifier(&self) -> Result<Object<dyn IEventNotifier>>;
        [501] fn open_game_card_detection_event_notifier(&self)
            -> Result<Object<dyn IEventNotifier>>;
        [510, V5_0_0..] fn open_system_data_update_event_notifier(&self)
            -> Result<Object<dyn IEventNotifier>>;
        [511, V5_0_0..] fn notify_system_data_update_event(&self) -> Result;
        [600, ..=V3_0_2] fn set_current_posix_time(&self, posix_time: i64) -> Result;
        #[doc(alias = "GetRightsId")]
        [606, V2_0_0..] fn rights_id(&self, program_id: ProgramId, storage_id: StorageId)
            -> Result<RightsId>;
        [607, V2_0_0..] fn register_external_key(&self, rights_id: RightsId, access_key: [u8; 0x10])
            -> Result;
        [608, V2_0_0..] fn unregister_all_external_key(&self) -> Result;
        #[doc(alias = "GetRightsIdByPath")]
        [609, V2_0_0..=V15_0_1] fn rights_id_by_path(&self, path: InStruct<'_, Path>)
            -> Result<RightsId>;
        /// Upstream has no upper version here, although the ID gets another meaning in 16.0.0.
        #[doc(alias = "GetRightsIdAndKeyGenerationByPathObsolete")]
        [610, V3_0_0..=V15_0_1] fn rights_id_and_key_generation_by_path_obsolete(
            &self,
            path: InStruct<'_, Path>,
        ) -> Result<(RightsId, u8)>;
        #[doc(alias = "GetRightsIdAndKeyGenerationByPath")]
        [610, V16_0_0..] fn rights_id_and_key_generation_by_path(
            &self,
            path: InStruct<'_, Path>,
            attributes: ContentAttributes,
        ) -> Result<(RightsId, u8)>;
        [611, V4_0_0..] fn set_current_posix_time_with_time_difference(
            &self,
            posix_time: i64,
            time_difference: i32,
        ) -> Result;
        #[doc(alias = "GetFreeSpaceSizeForSaveData")]
        [612, V4_0_0..] fn free_space_size_for_save_data(&self, space_id: SaveDataSpaceId)
            -> Result<i64>;
        [613, V4_0_0..] fn verify_save_data_file_system_by_save_data_space_id(&self) -> Result;
        [614, V4_0_0..] fn corrupt_save_data_file_system_by_save_data_space_id(&self) -> Result;
        [615, V5_0_0..] fn query_save_data_internal_storage_total_size(&self) -> Result;
        #[doc(alias = "GetSaveDataCommitId")]
        [616, V6_0_0..] fn save_data_commit_id(&self) -> Result;
        [617, V7_0_0..] fn unregister_external_key(&self, rights_id: RightsId) -> Result;
        #[doc(alias = "GetProgramId")]
        [618, V17_0_0..] fn program_id(
            &self,
            path: InStruct<'_, Path>,
            attributes: ContentAttributes,
        ) -> Result<ProgramId>;
        [620, V2_0_0..] fn set_sd_card_encryption_seed(&self, seed: EncryptionSeed) -> Result;
        [630, V4_0_0..] fn set_sd_card_accessibility(&self, accessible: bool) -> Result;
        [631, V4_0_0..] fn is_sd_card_accessible(&self) -> Result<bool>;
        [640, V4_0_0..=V7_0_1] fn is_signed_system_partition_on_sd_card_valid(&self)
            -> Result<bool>;
        [700, V5_0_0..] fn open_access_failure_detection_event_notifier(&self) -> Result;
        [800, V2_0_0..] fn get_and_clear_error_info(&self) -> Result<FileSystemProxyErrorInfo>;
        /// Takes `count` times [`ProgramIndexMapInfo`](ams_fs::ProgramIndexMapInfo).
        [810, V7_0_0..] fn register_program_index_map_info(&self, buffer: InBuffer<'_>, count: i32)
            -> Result;
        [1000, ..=V9_2_0] fn set_bis_root_for_host(
            &self,
            id: BisPartitionId,
            path: InStruct<'_, Path>,
        ) -> Result;
        [1001] fn set_save_data_size(&self, size: i64, journal_size: i64) -> Result;
        [1002] fn set_save_data_root_path(&self, path: InStruct<'_, Path>) -> Result;
        [1003, ..=V21_2_0] fn disable_auto_save_data_creation(&self) -> Result;
        [1004] fn set_global_access_log_mode(&self, mode: AccessLogMode) -> Result;
        #[doc(alias = "GetGlobalAccessLogMode")]
        [1005] fn global_access_log_mode(&self) -> Result<AccessLogMode>;
        [1006] fn output_access_log_to_sd_card(&self, buffer: InBuffer<'_>) -> Result;
        [1007, V4_0_0..] fn register_update_partition(&self) -> Result;
        [1008, V4_0_0..] fn open_registered_update_partition(&self)
            -> Result<Object<dyn IFileSystem>>;
        [1009, V4_0_0..] fn get_and_clear_memory_report_info(&self) -> Result<MemoryReportInfo>;
        /// Returns the index of the program and the number of programs.
        #[doc(alias = "GetProgramIndexForAccessLog")]
        [1011, V7_0_0..] fn program_index_for_access_log(&self) -> Result<(u32, u32)>;
        #[doc(alias = "GetFsStackUsage")]
        [1012, V9_0_0..] fn fs_stack_usage(&self, stack_type: u32) -> Result<u32>;
        [1013, V9_0_0..] fn unset_save_data_root_path(&self) -> Result;
        [1014, V10_0_0..=V10_2_0] fn output_multi_program_tag_access_log(&self) -> Result;
        [1016, V11_0_0..] fn flush_access_log_on_sd_card(&self) -> Result;
        [1017, V11_0_0..] fn output_application_info_access_log(&self) -> Result;
        [1018, V13_0_0..] fn register_debug_configuration(&self, key: u32, value: i64) -> Result;
        [1019, V13_0_0..] fn unregister_debug_configuration(&self, key: u32) -> Result;
        [1100, V4_0_0..] fn override_save_data_transfer_token_sign_verification_key(
            &self,
            buffer: InBuffer<'_>,
        ) -> Result;
        [1110, V6_0_0..] fn corrupt_save_data_file_system_by_offset(
            &self,
            space_id: SaveDataSpaceId,
            save_data_id: u64,
            offset: i64,
        ) -> Result;
    }
}
