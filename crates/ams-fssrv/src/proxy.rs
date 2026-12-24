// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_fs::{
    AccessLogMode, BisPartitionId, CodeVerificationData, ContentAttributes, ContentStorageId,
    EncryptionSeed, FileSystem, FileSystemProxyErrorInfo, FileSystemProxyType, GameCardHandle,
    GameCardPartition, HashSalt, ImageDirectoryId, MemoryReportInfo, MountHostOption, PathBuf,
    PathFlags, RightsId, SaveDataAttribute, SaveDataCreationInfo, SaveDataMetaInfo,
    SaveDataSpaceId,
};
use ams_fssrv_adapters::{FileSystemInterfaceAdapter, FileSystemObjectPools};
use ams_fssrv_sf::{
    IDeviceOperator, IEventNotifier, IFileSystem, IFileSystemProxy, IFileSystemProxyForLoader,
    IStorage, Path,
};
use ams_ncm_types::{DataId, ProgramId, StorageId};
use ams_results::{Result, fs};
use ams_sf::{ClientProcessId, InBuffer, InStruct, Object, ObjectPool, OutBuffer, OutStruct};

static FILE_SYSTEMS: ObjectPool<FileSystemInterfaceAdapter, 0x40> = ObjectPool::new();
static OPEN_FILES: FileSystemObjectPools<0x100, 0x40> = FileSystemObjectPools::new();

/// Opens directories of the computer that a developer connects to the console.
#[doc(alias = "ILocalFileSystemCreator")]
pub trait HostFileSystemCreator: Sync {
    /// With `is_case_sensitive`, a name in the wrong case is not found, even if the computer finds
    /// it.
    fn create(
        &self,
        path: ams_fs::Path<'_>,
        is_case_sensitive: bool,
    ) -> Result<Arc<dyn FileSystem>>;
}

/// The object behind `fsp-srv` and `fsp-ldr`.
///
/// Only the file systems of a computer work, because upstream does not have more yet. All other
/// commands fail with [`fs::NOT_IMPLEMENTED`], where upstream ends the program.
#[doc(alias = "FileSystemProxyImpl")]
pub struct FileSystemProxy {
    host_file_systems: Option<&'static dyn HostFileSystemCreator>,
}

impl FileSystemProxy {
    /// Without `host_file_systems`, the file systems of a computer are not allowed.
    pub const fn new(host_file_systems: Option<&'static dyn HostFileSystemCreator>) -> Self {
        Self { host_file_systems }
    }
}

impl fmt::Debug for FileSystemProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileSystemProxy").finish_non_exhaustive()
    }
}

/// Makes commands that only return an error.
macro_rules! commands_without_effect {
    ($error:expr; $(fn $name:ident($($argument:ty),*) $(-> $output:ty)?;)+) => {$(
        fn $name(&self $(, _: $argument)*) -> Result$(<$output>)? {
            Err($error)
        }
    )+};
}

impl IFileSystemProxy for FileSystemProxy {
    /// Does nothing, because the commands that depend on the process do not work yet.
    fn set_current_process(&self, _client: ClientProcessId) -> Result {
        Ok(())
    }

    fn open_host_file_system(&self, path: InStruct<'_, Path>) -> Result<Object<dyn IFileSystem>> {
        self.open_host_file_system_with_option(path, MountHostOption::empty())
    }

    fn open_host_file_system_with_option(
        &self,
        path: InStruct<'_, Path>,
        option: MountHostOption,
    ) -> Result<Object<dyn IFileSystem>> {
        let path = path.read();
        let path = path.as_bytes();
        let flags = PathFlags::WINDOWS_PATH | PathFlags::RELATIVE_PATH | PathFlags::EMPTY_PATH;
        let normalized_path = if path.starts_with(b"//") {
            PathBuf::new(path, flags)?
        } else {
            PathBuf::with_replaced_unc(path, flags)?
        };

        let file_system = self
            .host_file_systems
            .ok_or(fs::PERMISSION_DENIED_FOR_CREATE_HOST_FILE_SYSTEM)?
            .create(
                normalized_path.as_path(),
                option.contains(MountHostOption::PSEUDO_CASE_SENSITIVE),
            )?;

        // With an empty path, the client gets all drives and starts its paths with one.
        let flags = if path.is_empty() {
            PathFlags::WINDOWS_PATH
        } else {
            PathFlags::empty()
        };
        let adapter =
            FileSystemInterfaceAdapter::new(file_system, &OPEN_FILES).with_path_flags(flags);
        FILE_SYSTEMS
            .insert(adapter)
            .ok_or(fs::ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_PROXY_IMPL_A)
    }

    commands_without_effect! {
        fs::NOT_IMPLEMENTED;
        fn open_file_system(InStruct<'_, Path>, FileSystemProxyType) -> Object<dyn IFileSystem>;
        fn open_data_file_system_by_current_process() -> Object<dyn IFileSystem>;
        fn open_file_system_with_patch(ProgramId, FileSystemProxyType) -> Object<dyn IFileSystem>;
        fn open_file_system_with_id_obsolete(InStruct<'_, Path>, ProgramId, FileSystemProxyType) -> Object<dyn IFileSystem>;
        fn open_data_file_system_by_program_id(ProgramId) -> Object<dyn IFileSystem>;
        fn open_file_system_with_id(InStruct<'_, Path>, ContentAttributes, ProgramId, FileSystemProxyType) -> Object<dyn IFileSystem>;
        fn open_bis_file_system(InStruct<'_, Path>, BisPartitionId) -> Object<dyn IFileSystem>;
        fn open_bis_storage(BisPartitionId) -> Object<dyn IStorage>;
        fn invalidate_bis_cache();
        fn open_sd_card_file_system() -> Object<dyn IFileSystem>;
        fn format_sd_card_file_system();
        fn delete_save_data_file_system(u64);
        fn create_save_data_file_system(SaveDataAttribute, SaveDataCreationInfo, SaveDataMetaInfo);
        fn create_save_data_file_system_by_system_save_data_id(SaveDataAttribute, SaveDataCreationInfo);
        fn register_save_data_file_system_atomic_deletion(InBuffer<'_>);
        fn delete_save_data_file_system_by_save_data_space_id(SaveDataSpaceId, u64);
        fn format_sd_card_dry_run();
        fn is_ex_fat_supported() -> bool;
        fn delete_save_data_file_system_by_save_data_attribute(SaveDataSpaceId, SaveDataAttribute);
        fn open_game_card_storage(GameCardHandle, GameCardPartition) -> Object<dyn IStorage>;
        fn open_game_card_file_system(GameCardHandle, GameCardPartition) -> Object<dyn IFileSystem>;
        fn extend_save_data_file_system(SaveDataSpaceId, u64, i64, i64);
        fn delete_cache_storage(u16);
        fn cache_storage_size(u16) -> (i64, i64);
        fn create_save_data_file_system_with_hash_salt(SaveDataAttribute, SaveDataCreationInfo, SaveDataMetaInfo, HashSalt);
        fn open_save_data_file_system(SaveDataSpaceId, SaveDataAttribute) -> Object<dyn IFileSystem>;
        fn open_save_data_file_system_by_system_save_data_id(SaveDataSpaceId, SaveDataAttribute) -> Object<dyn IFileSystem>;
        fn open_read_only_save_data_file_system(SaveDataSpaceId, SaveDataAttribute) -> Object<dyn IFileSystem>;
        fn read_save_data_file_system_extra_data_by_save_data_space_id(OutBuffer<'_>, SaveDataSpaceId, u64);
        fn read_save_data_file_system_extra_data(OutBuffer<'_>, u64);
        fn write_save_data_file_system_extra_data(u64, SaveDataSpaceId, InBuffer<'_>);
        fn open_image_directory_file_system(ImageDirectoryId) -> Object<dyn IFileSystem>;
        fn open_content_storage_file_system(ContentStorageId) -> Object<dyn IFileSystem>;
        fn open_data_storage_by_current_process() -> Object<dyn IStorage>;
        fn open_data_storage_by_program_id(ProgramId) -> Object<dyn IStorage>;
        fn open_data_storage_by_data_id(DataId, StorageId) -> Object<dyn IStorage>;
        fn open_patch_data_storage_by_current_process() -> Object<dyn IStorage>;
        fn open_data_file_system_with_program_index(u8) -> Object<dyn IFileSystem>;
        fn open_data_storage_with_program_index(u8) -> Object<dyn IStorage>;
        fn open_data_storage_by_path_obsolete(InStruct<'_, Path>, FileSystemProxyType) -> Object<dyn IStorage>;
        fn open_data_storage_by_path(InStruct<'_, Path>, ContentAttributes, FileSystemProxyType) -> Object<dyn IStorage>;
        fn open_device_operator() -> Object<dyn IDeviceOperator>;
        fn open_sd_card_detection_event_notifier() -> Object<dyn IEventNotifier>;
        fn open_game_card_detection_event_notifier() -> Object<dyn IEventNotifier>;
        fn open_system_data_update_event_notifier() -> Object<dyn IEventNotifier>;
        fn notify_system_data_update_event();
        fn set_current_posix_time(i64);
        fn rights_id(ProgramId, StorageId) -> RightsId;
        fn register_external_key(RightsId, [u8; 0x10]);
        fn unregister_all_external_key();
        fn rights_id_by_path(InStruct<'_, Path>) -> RightsId;
        fn rights_id_and_key_generation_by_path_obsolete(InStruct<'_, Path>) -> (RightsId, u8);
        fn rights_id_and_key_generation_by_path(InStruct<'_, Path>, ContentAttributes) -> (RightsId, u8);
        fn set_current_posix_time_with_time_difference(i64, i32);
        fn free_space_size_for_save_data(SaveDataSpaceId) -> i64;
        fn verify_save_data_file_system_by_save_data_space_id();
        fn corrupt_save_data_file_system_by_save_data_space_id();
        fn query_save_data_internal_storage_total_size();
        fn save_data_commit_id();
        fn unregister_external_key(RightsId);
        fn program_id(InStruct<'_, Path>, ContentAttributes) -> ProgramId;
        fn set_sd_card_encryption_seed(EncryptionSeed);
        fn set_sd_card_accessibility(bool);
        fn is_sd_card_accessible() -> bool;
        fn is_signed_system_partition_on_sd_card_valid() -> bool;
        fn open_access_failure_detection_event_notifier();
        fn get_and_clear_error_info() -> FileSystemProxyErrorInfo;
        fn register_program_index_map_info(InBuffer<'_>, i32);
        fn set_bis_root_for_host(BisPartitionId, InStruct<'_, Path>);
        fn set_save_data_size(i64, i64);
        fn set_save_data_root_path(InStruct<'_, Path>);
        fn disable_auto_save_data_creation();
        fn set_global_access_log_mode(AccessLogMode);
        fn global_access_log_mode() -> AccessLogMode;
        fn output_access_log_to_sd_card(InBuffer<'_>);
        fn register_update_partition();
        fn open_registered_update_partition() -> Object<dyn IFileSystem>;
        fn get_and_clear_memory_report_info() -> MemoryReportInfo;
        fn program_index_for_access_log() -> (u32, u32);
        fn fs_stack_usage(u32) -> u32;
        fn unset_save_data_root_path();
        fn output_multi_program_tag_access_log();
        fn flush_access_log_on_sd_card();
        fn output_application_info_access_log();
        fn register_debug_configuration(u32, i64);
        fn unregister_debug_configuration(u32);
        fn override_save_data_transfer_token_sign_verification_key(InBuffer<'_>);
        fn corrupt_save_data_file_system_by_offset(SaveDataSpaceId, u64, i64);
    }
}

impl IFileSystemProxyForLoader for FileSystemProxy {
    fn set_current_process(&self, client: ClientProcessId) -> Result {
        IFileSystemProxy::set_current_process(self, client)
    }

    commands_without_effect! {
        fs::NOT_IMPLEMENTED;
        fn open_code_file_system_deprecated(InStruct<'_, Path>, ProgramId) -> Object<dyn IFileSystem>;
        fn open_code_file_system_deprecated2(OutStruct<'_, CodeVerificationData>, InStruct<'_, Path>, ProgramId) -> Object<dyn IFileSystem>;
        fn open_code_file_system_deprecated3(OutStruct<'_, CodeVerificationData>, InStruct<'_, Path>, ContentAttributes, ProgramId) -> Object<dyn IFileSystem>;
        fn open_code_file_system_deprecated4(OutBuffer<'_>, InStruct<'_, Path>, ContentAttributes, ProgramId) -> Object<dyn IFileSystem>;
        fn open_code_file_system(OutBuffer<'_>, ContentAttributes, ProgramId, StorageId) -> Object<dyn IFileSystem>;
        fn is_archived_program(u64) -> bool;
    }
}

/// What further clients of `fsp-ldr` get after the first one.
#[doc(alias = "InvalidFileSystemProxyImplForLoader")]
#[derive(Debug)]
pub struct InvalidFileSystemProxyForLoader;

impl IFileSystemProxyForLoader for InvalidFileSystemProxyForLoader {
    commands_without_effect! {
        fs::PORT_ACCEPTABLE_COUNT_LIMITED;
        fn open_code_file_system_deprecated(InStruct<'_, Path>, ProgramId) -> Object<dyn IFileSystem>;
        fn open_code_file_system_deprecated2(OutStruct<'_, CodeVerificationData>, InStruct<'_, Path>, ProgramId) -> Object<dyn IFileSystem>;
        fn open_code_file_system_deprecated3(OutStruct<'_, CodeVerificationData>, InStruct<'_, Path>, ContentAttributes, ProgramId) -> Object<dyn IFileSystem>;
        fn open_code_file_system_deprecated4(OutBuffer<'_>, InStruct<'_, Path>, ContentAttributes, ProgramId) -> Object<dyn IFileSystem>;
        fn open_code_file_system(OutBuffer<'_>, ContentAttributes, ProgramId, StorageId) -> Object<dyn IFileSystem>;
        fn is_archived_program(u64) -> bool;
        fn set_current_process(ClientProcessId);
    }
}
