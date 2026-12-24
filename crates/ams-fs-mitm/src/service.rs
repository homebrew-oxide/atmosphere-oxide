// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_fs::{
    BisPartitionId, ContentAttributes, FileSystem, FileSystemProxyType, OpenDirectoryMode, Path,
    ProgramIndexMapInfo, ReadOnlyFileSystem, ReadOnlyStorage, SaveDataAttribute, SaveDataSpaceId,
    SaveDataType, Storage, try_arc, try_buffer,
};
use ams_fs_client::{
    RemoteFileSystem, RemoteStorage, RemoteStorageForBatchRead, ServiceObject, file_system_proxy,
};
use ams_fssrv_adapters::{
    FileSystemInterfaceAdapter, FileSystemObjectPools, StorageInterfaceAdapter,
    StorageInterfaceAdapterForBatchRead,
};
use ams_fssrv_sf::{
    FileSystemClient, IFileSystem, IStorage, IStorageForBatchRead, Path as EncodedPath,
};
use ams_fssystem_fs::{DirectoryRedirectionFileSystem, SubDirectoryFileSystem};
use ams_mitm_core::{SD_CARD, console, prodinfo, sd_card, settings};
use ams_ncm_types::{DataId, ProgramId, StorageId, SystemAppletId, SystemProgramId};
use ams_os::Mutex;
use ams_pm::Information;
use ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION;
use ams_results::{Error, Result, fs, svc};
use ams_sf::{
    Connection, ForwardObject, ForwardSession, InBuffer, InStruct, Object, ObjectId, ObjectPool,
    ObjectWithId, mitm_interface,
};
use ams_sm::{MitmProcessInfo, ServiceManager};

use crate::configuration;
use crate::file_systems::{LayeredFileSystem, open_save_data};
use crate::layered::LayeredStorage;
use crate::storage::{
    Boot0Storage, CalibrationBinaryStorage, CustomPublicKeyBoot0Storage, FakeCalibration,
    SECURE_BACKUP, has_custom_public_key,
};

/// The folder with the pages that the homebrew loader shows in the browser.
#[doc(alias = "AtmosphereHblWebContentDirPath")]
const HBL_WEB_CONTENT: Path<'_> = Path::from_static("/atmosphere/hbl_html");
/// The folder with the pages of other programs, next to their other files.
#[doc(alias = "ProgramWebContentDir")]
const PROGRAM_WEB_CONTENT: &str = "manual_html";

mitm_interface! {
    /// The commands of `fsp-srv` that change.
    ///
    /// Upstream also has 206 and 213, which open the data of a program by its path. It never
    /// changes their results, and tells clients with overrides that they succeeded without an
    /// object. Here they always go to the real service.
    pub trait IFsMitmInterface(0x7DF3_4ED2) => FsMitmClient {
        [7, V2_0_0..] fn open_file_system_with_patch(
            &self,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<ObjectWithId<dyn IFileSystem>>;
        [8, V2_0_0..] fn open_file_system_with_id_obsolete(
            &self,
            path: InStruct<'_, EncodedPath>,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<ObjectWithId<dyn IFileSystem>>;
        [10, V16_0_0..] fn open_file_system_with_id(
            &self,
            path: InStruct<'_, EncodedPath>,
            attributes: ContentAttributes,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<ObjectWithId<dyn IFileSystem>>;
        [12] fn open_bis_storage(&self, id: BisPartitionId) -> Result<ObjectWithId<dyn IStorage>>;
        [18] fn open_sd_card_file_system(&self) -> Result<ObjectWithId<dyn IFileSystem>>;
        [51] fn open_save_data_file_system(
            &self,
            space_id: SaveDataSpaceId,
            attribute: SaveDataAttribute,
        ) -> Result<ObjectWithId<dyn IFileSystem>>;
        [200] fn open_data_storage_by_current_process(&self) -> Result<ObjectWithId<dyn IStorage>>;
        [201, V3_0_0..] fn open_data_storage_by_program_id(&self, program_id: ProgramId)
            -> Result<ObjectWithId<dyn IStorage>>;
        [202] fn open_data_storage_by_data_id(&self, data_id: DataId, storage_id: StorageId)
            -> Result<ObjectWithId<dyn IStorage>>;
        [205, V7_0_0..] fn open_data_storage_with_program_index(&self, index: u8)
            -> Result<ObjectWithId<dyn IStorage>>;
        [210, V23_0_0..] fn open_data_storage_by_current_process_for_batch_read(&self)
            -> Result<ObjectWithId<dyn IStorageForBatchRead>>;
        [211, V23_0_0..] fn open_data_storage_by_program_id_for_batch_read(
            &self,
            program_id: ProgramId,
        ) -> Result<ObjectWithId<dyn IStorageForBatchRead>>;
        [212, V23_0_0..] fn open_data_storage_with_program_index_for_batch_read(&self, index: u8)
            -> Result<ObjectWithId<dyn IStorageForBatchRead>>;
        [810, V7_0_0..] fn register_program_index_map_info(&self, buffer: InBuffer<'_>, count: i32)
            -> Result;
    }
}

/// Which programs belong to an application with several of them, as `ns` tells the real service.
#[doc(alias = "g_program_index_map_info_manager")]
static PROGRAM_INDEX_MAP: Mutex<Vec<ProgramIndexMapInfo>> = Mutex::new(Vec::new());

/// Returns another program of the same application.
#[doc(alias = "ProgramIndexMapInfoManager::GetProgramId")]
fn program_with_index(program_id: ProgramId, index: u8) -> Option<ProgramId> {
    let map = PROGRAM_INDEX_MAP.lock();
    let base = map.iter().find(|info| info.program_id == program_id)?;
    let base = base.base_program_id;
    map.iter()
        .find(|info| info.base_program_id == base && info.program_index == index)
        .map(|info| info.program_id)
}

/// The data that `prodinfo` has for programs.
struct Prodinfo;

impl FakeCalibration for Prodinfo {
    fn read_blank(&self, offset: i64, buffer: &mut [u8]) -> Result {
        prodinfo::read_blank_calibration_binary(offset, buffer)
    }

    fn write_blank(&self, offset: i64, buffer: &[u8]) -> Result {
        prodinfo::write_blank_calibration_binary(offset, buffer)
    }

    fn read_secure_backup(&self, offset: i64, buffer: &mut [u8]) -> Result {
        prodinfo::read_fake_secure_backup(offset - SECURE_BACKUP.start, buffer)
    }

    fn write_secure_backup(&self, offset: i64, buffer: &[u8]) -> Result {
        prodinfo::write_fake_secure_backup(offset - SECURE_BACKUP.start, buffer)
    }
}

const MAX_FILE_SYSTEMS: usize = 0x40;
const MAX_FILES: usize = 0x400;
const MAX_DIRECTORIES: usize = 0x100;
const MAX_STORAGES: usize = 0x100;

const NO_MEMORY: Error = fs::ALLOCATION_MEMORY_FAILED_ALLOCATE_SHARED;

/// Makes the object of a client for a file system. It has the ID of an object of the real service.
#[doc(alias = "MakeSharedFileSystem")]
fn serve_file_system(
    file_system: impl FileSystem + 'static,
    id: Option<ObjectId>,
) -> Result<ObjectWithId<dyn IFileSystem>> {
    static FILE_SYSTEMS: ObjectPool<FileSystemInterfaceAdapter, MAX_FILE_SYSTEMS> =
        ObjectPool::new();
    static FILES: FileSystemObjectPools<MAX_FILES, MAX_DIRECTORIES> = FileSystemObjectPools::new();

    let adapter = FileSystemInterfaceAdapter::new(try_arc(file_system, NO_MEMORY)?, &FILES);
    let object = FILE_SYSTEMS.insert(adapter).ok_or(NO_MEMORY)?;
    Ok(ObjectWithId(object, id))
}

#[doc(alias = "MakeSharedStorage")]
fn serve_storage(
    storage: impl Storage + 'static,
    id: Option<ObjectId>,
) -> Result<ObjectWithId<dyn IStorage>> {
    static STORAGES: ObjectPool<StorageInterfaceAdapter, MAX_STORAGES> = ObjectPool::new();

    let adapter = StorageInterfaceAdapter::new(try_arc(storage, NO_MEMORY)?);
    let object = STORAGES.insert(adapter).ok_or(NO_MEMORY)?;
    Ok(ObjectWithId(object, id))
}

#[doc(alias = "MakeSharedStorageForBatchRead")]
fn serve_storage_for_batch_read(
    storage: LayeredStorage,
    id: Option<ObjectId>,
) -> Result<ObjectWithId<dyn IStorageForBatchRead>> {
    static STORAGES: ObjectPool<StorageInterfaceAdapterForBatchRead, MAX_STORAGES> =
        ObjectPool::new();

    let adapter = StorageInterfaceAdapterForBatchRead::new(try_arc(storage, NO_MEMORY)?);
    let object = STORAGES.insert(adapter).ok_or(NO_MEMORY)?;
    Ok(ObjectWithId(object, id))
}

/// Opens the SD card with the session of this program. The ID of the object is in no other domain of
/// the real service, so it can be the one of an object for a client.
#[doc(alias = "fsOpenSdCardFileSystem")]
fn open_sd_card() -> Result<(RemoteFileSystem<ServiceObject>, Option<ObjectId>)> {
    let client = file_system_proxy().open_sd_card_file_system()?;
    let client = client.ok_or(svc::INVALID_HANDLE)?;
    let id = client.connection().object_id();
    Ok((client.into(), id))
}

fn has_hbl_web_content() -> bool {
    sd_card::file_system()
        .and_then(|sd_card| sd_card.open_directory(HBL_WEB_CONTENT, OpenDirectoryMode::DIRECTORY))
        .is_ok()
}

fn is_hbl(program_id: ProgramId) -> bool {
    ServiceManager::open()
        .and_then(|services| Information::open(&services))
        .and_then(|information| information.is_hbl_program_id(program_id))
        == Ok(true)
}

#[doc(alias = "OpenHblWebContentFileSystem")]
fn open_hbl_web_content(program_id: ProgramId) -> Result<ObjectWithId<dyn IFileSystem>> {
    if !is_hbl(program_id) || !has_hbl_web_content() {
        return Err(SHOULD_FORWARD_TO_SESSION);
    }
    let (sd_card, id) = open_sd_card()?;
    let content = SubDirectoryFileSystem::new(sd_card, HBL_WEB_CONTENT)?;
    serve_file_system(ReadOnlyFileSystem(content), id)
}

#[doc(alias = "OpenProgramSpecificWebContentFileSystem")]
fn open_program_web_content(
    program_id: ProgramId,
    open_original: impl FnOnce() -> Result<Option<FileSystemClient<ForwardObject>>>,
) -> Result<ObjectWithId<dyn IFileSystem>> {
    if !sd_card::has_manual_html(program_id) {
        return Err(SHOULD_FORWARD_TO_SESSION);
    }
    let (sd_card, id) = open_sd_card()?;
    let path = sd_card::contents_path(program_id, PROGRAM_WEB_CONTENT)?;
    let content = SubDirectoryFileSystem::new(sd_card, path.as_path())?;
    match open_original() {
        Ok(Some(original)) => {
            let original = RemoteFileSystem::from(original);
            serve_file_system(LayeredFileSystem::new(content, original), id)
        }
        // The program does not need to have pages itself.
        _ => serve_file_system(ReadOnlyFileSystem(content), id),
    }
}

/// The service for one client.
#[doc(alias = "FsMitmService")]
pub(crate) struct FsMitm {
    pub client: MitmProcessInfo,
    pub service: Object<ForwardSession>,
}

impl FsMitm {
    /// Programs that this server has something for, before the home menu starts.
    ///
    /// These are all that are not a part of the system, `ns` for the SD card and the programs of
    /// applications, `settings` for the calibration data, and the ones that open shared data like
    /// fonts, which is `glue` since 16.0.0.
    #[doc(alias = "ShouldMitmProgramId")]
    fn should_mitm_program(program_id: ProgramId) -> bool {
        !program_id.is_system_program()
            || [
                SystemProgramId::NS,
                SystemProgramId::SETTINGS,
                SystemProgramId::SDB,
                SystemProgramId::GLUE,
            ]
            .iter()
            .any(|id| id.0 == program_id.0)
    }

    pub fn should_mitm(client: &MitmProcessInfo) -> bool {
        static HAS_STARTED_HOME_MENU: AtomicBool = AtomicBool::new(false);

        let home_menus = [SystemAppletId::QLAUNCH, SystemAppletId::MAINTENANCE_MENU];
        if home_menus.iter().any(|id| id.0 == client.program_id) {
            HAS_STARTED_HOME_MENU.store(true, Relaxed);
        }
        HAS_STARTED_HOME_MENU.load(Relaxed)
            || Self::should_mitm_program(ProgramId(client.program_id))
    }

    /// Returns the real service. Its requests have the process ID of the client.
    fn real(&self) -> FsMitmClient<Object<ForwardSession>> {
        self.service.clone().into()
    }

    fn program_id(&self) -> ProgramId {
        ProgramId(self.client.program_id)
    }

    fn is_program(&self, program_id: SystemProgramId) -> bool {
        self.client.program_id == program_id.0
    }

    #[doc(alias = "OpenWebContentFileSystem")]
    fn open_web_content(
        &self,
        program_id: ProgramId,
        fs_type: FileSystemProxyType,
        open_original: impl FnOnce() -> Result<Option<FileSystemClient<ForwardObject>>>,
    ) -> Result<ObjectWithId<dyn IFileSystem>> {
        if !self.program_id().is_web_applet() || fs_type != FileSystemProxyType::MANUAL {
            return Err(SHOULD_FORWARD_TO_SESSION);
        }
        if let Ok(file_system) = open_hbl_web_content(program_id) {
            return Ok(file_system);
        }
        if !self.client.override_status.is_program_specific() {
            return Err(SHOULD_FORWARD_TO_SESSION);
        }
        open_program_web_content(program_id, open_original)
    }

    /// Fails if a program does not get its own image, or if there is none for `program_id`.
    fn check_romfs_override(&self, program_id: ProgramId) -> Result {
        match self.client.override_status.is_program_specific()
            && sd_card::has_romfs_content(program_id)
        {
            true => Ok(()),
            false => Err(SHOULD_FORWARD_TO_SESSION),
        }
    }

    fn program_with_index(&self, index: u8) -> Result<ProgramId> {
        program_with_index(self.program_id(), index).ok_or(SHOULD_FORWARD_TO_SESSION)
    }

    /// Returns whether the client can write to a partition without protection of its own.
    fn can_write_bis(&self, id: BisPartitionId) -> bool {
        // Homebrew can always write to the system for updates. An old program for them does not
        // notice when it cannot, and leaves a console that does not start.
        let is_firmware = (BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_1.0
            ..=BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_6.0)
            .contains(&id.0)
            || id == BisPartitionId::BOOT_PARTITION_2_ROOT;
        self.program_id().is_system_program()
            || self.client.override_status.is_hbl()
                && (is_firmware || settings::is_enabled("enable_hbl_bis_write"))
    }
}

/// Opens an object with the real service and returns it with its ID.
macro_rules! open_real {
    ($storage:ident, $client:expr) => {{
        let client = $client?.ok_or(svc::INVALID_HANDLE)?;
        let id = client.connection().object_id();
        ($storage::from(client), id)
    }};
}

/// Returns whether the first boot loader is not from Nintendo. It only looks once.
#[doc(alias("IsBoot0CustomPublicKey", "DetectBoot0CustomPublicKey"))]
fn is_custom_boot0(storage: &impl Storage, is_mariko: bool) -> Result<bool> {
    static IS_CUSTOM: Mutex<Option<bool>> = Mutex::new(None);
    let mut is_custom = IS_CUSTOM.lock();
    if let Some(is_custom) = *is_custom {
        return Ok(is_custom);
    }
    let key = &configuration().custom_public_key;
    Ok(*is_custom.insert(has_custom_public_key(storage, is_mariko, key)?))
}

impl IFsMitmInterface for FsMitm {
    fn open_file_system_with_patch(
        &self,
        program_id: ProgramId,
        fs_type: FileSystemProxyType,
    ) -> Result<ObjectWithId<dyn IFileSystem>> {
        self.open_web_content(program_id, fs_type, || {
            self.real().open_file_system_with_patch(program_id, fs_type)
        })
    }

    fn open_file_system_with_id_obsolete(
        &self,
        path: InStruct<'_, EncodedPath>,
        program_id: ProgramId,
        fs_type: FileSystemProxyType,
    ) -> Result<ObjectWithId<dyn IFileSystem>> {
        self.open_web_content(program_id, fs_type, || {
            self.real()
                .open_file_system_with_id_obsolete(&path.read(), program_id, fs_type)
        })
    }

    fn open_file_system_with_id(
        &self,
        path: InStruct<'_, EncodedPath>,
        _attributes: ContentAttributes,
        program_id: ProgramId,
        fs_type: FileSystemProxyType,
    ) -> Result<ObjectWithId<dyn IFileSystem>> {
        self.open_web_content(program_id, fs_type, || {
            let attributes = ContentAttributes::empty();
            self.real()
                .open_file_system_with_id(&path.read(), attributes, program_id, fs_type)
        })
    }

    fn open_bis_storage(&self, id: BisPartitionId) -> Result<ObjectWithId<dyn IStorage>> {
        let (storage, object_id) = open_real!(RemoteStorage, self.real().open_bis_storage(id));
        let is_ns = self.is_program(SystemProgramId::NS);
        match id {
            BisPartitionId::BOOT_PARTITION_1_ROOT => {
                let is_mariko = console().is_mariko();
                if is_custom_boot0(&storage, is_mariko)? {
                    let storage = CustomPublicKeyBoot0Storage::new(storage, is_mariko, is_ns);
                    return serve_storage(storage, object_id);
                }
                let is_hbl = self.client.override_status.is_hbl();
                let is_patched = configuration().is_rcm_bug_patched;
                let storage = Boot0Storage::new(storage, is_patched, is_ns, is_hbl);
                serve_storage(storage, object_id)
            }
            BisPartitionId::CALIBRATION_BINARY => {
                let is_blank = prodinfo::should_read_blank_calibration_binary();
                let can_write = prodinfo::is_write_to_calibration_binary_allowed();
                let storage = CalibrationBinaryStorage::new(storage, Prodinfo, is_blank, can_write);
                serve_storage(storage, object_id)
            }
            _ if self.can_write_bis(id) => serve_storage(storage, object_id),
            _ => serve_storage(ReadOnlyStorage(storage), object_id),
        }
    }

    fn open_sd_card_file_system(&self) -> Result<ObjectWithId<dyn IFileSystem>> {
        let emummc = console().emummc();
        let Some(emummc) = emummc.filter(|_| self.is_program(SystemProgramId::NS)) else {
            return Err(SHOULD_FORWARD_TO_SESSION);
        };
        let (sd_card, id) = open_real!(RemoteFileSystem, self.real().open_sd_card_file_system());
        let folder = Path::fixed(emummc.nintendo_path())?;
        let redirected =
            DirectoryRedirectionFileSystem::new(sd_card, Path::from_static("/Nintendo"), folder)?;
        serve_file_system(redirected, id)
    }

    fn open_save_data_file_system(
        &self,
        space_id: SaveDataSpaceId,
        attribute: SaveDataAttribute,
    ) -> Result<ObjectWithId<dyn IFileSystem>> {
        let is_game = self.client.override_status.is_hbl() || self.program_id().is_application();
        if !is_game
            || !settings::is_enabled("fsmitm_redirect_saves_to_sd")
            || !SD_CARD.has_content_specific_flag(self.program_id(), "redirect_save")
            || attribute.save_data_type != SaveDataType::ACCOUNT
        {
            return Err(SHOULD_FORWARD_TO_SESSION);
        }
        // The real service decides whether the save data exist and tells the error to the client.
        let original = self.real().open_save_data_file_system(space_id, attribute);
        let Ok(Some(original)) = original else {
            return Err(SHOULD_FORWARD_TO_SESSION);
        };

        let (sd_card, id) = open_sd_card()?;
        let program_id = match attribute.program_id {
            ProgramId::INVALID => self.program_id(),
            program_id => program_id,
        };
        let save_data = open_save_data(
            try_arc(sd_card, NO_MEMORY)?,
            &RemoteFileSystem::from(original),
            program_id,
            space_id,
            &attribute,
            console().emummc().is_some(),
        )?;
        serve_file_system(save_data, id)
    }

    fn open_data_storage_by_current_process(&self) -> Result<ObjectWithId<dyn IStorage>> {
        let program_id = self.program_id();
        self.check_romfs_override(program_id)?;
        let (storage, id) = open_real!(
            RemoteStorage,
            self.real().open_data_storage_by_current_process()
        );
        serve_storage(LayeredStorage::open(program_id, storage, true), id)
    }

    fn open_data_storage_by_program_id(
        &self,
        program_id: ProgramId,
    ) -> Result<ObjectWithId<dyn IStorage>> {
        self.check_romfs_override(program_id)?;
        let (storage, id) = open_real!(
            RemoteStorage,
            self.real().open_data_storage_by_program_id(program_id)
        );
        serve_storage(LayeredStorage::open(program_id, storage, true), id)
    }

    fn open_data_storage_by_data_id(
        &self,
        data_id: DataId,
        storage_id: StorageId,
    ) -> Result<ObjectWithId<dyn IStorage>> {
        // The files for data and for programs are in the same folder.
        let program_id = ProgramId(data_id.0);
        self.check_romfs_override(program_id)?;
        let (storage, id) = open_real!(
            RemoteStorage,
            self.real()
                .open_data_storage_by_data_id(data_id, storage_id)
        );
        serve_storage(LayeredStorage::open(program_id, storage, false), id)
    }

    fn open_data_storage_with_program_index(
        &self,
        index: u8,
    ) -> Result<ObjectWithId<dyn IStorage>> {
        let program_id = self.program_with_index(index)?;
        self.check_romfs_override(program_id)?;
        let (storage, id) = open_real!(
            RemoteStorage,
            self.real().open_data_storage_with_program_index(index)
        );
        serve_storage(LayeredStorage::open(program_id, storage, true), id)
    }

    fn open_data_storage_by_current_process_for_batch_read(
        &self,
    ) -> Result<ObjectWithId<dyn IStorageForBatchRead>> {
        let program_id = self.program_id();
        self.check_romfs_override(program_id)?;
        let (storage, id) = open_real!(
            RemoteStorageForBatchRead,
            self.real()
                .open_data_storage_by_current_process_for_batch_read()
        );
        serve_storage_for_batch_read(LayeredStorage::open(program_id, storage, true), id)
    }

    fn open_data_storage_by_program_id_for_batch_read(
        &self,
        program_id: ProgramId,
    ) -> Result<ObjectWithId<dyn IStorageForBatchRead>> {
        self.check_romfs_override(program_id)?;
        let (storage, id) = open_real!(
            RemoteStorageForBatchRead,
            self.real()
                .open_data_storage_by_program_id_for_batch_read(program_id)
        );
        serve_storage_for_batch_read(LayeredStorage::open(program_id, storage, true), id)
    }

    fn open_data_storage_with_program_index_for_batch_read(
        &self,
        index: u8,
    ) -> Result<ObjectWithId<dyn IStorageForBatchRead>> {
        let program_id = self.program_with_index(index)?;
        self.check_romfs_override(program_id)?;
        let (storage, id) = open_real!(
            RemoteStorageForBatchRead,
            self.real()
                .open_data_storage_with_program_index_for_batch_read(index)
        );
        serve_storage_for_batch_read(LayeredStorage::open(program_id, storage, true), id)
    }

    fn register_program_index_map_info(&self, buffer: InBuffer<'_>, count: i32) -> Result {
        // The client could change its memory after the real service has looked at it.
        let mut bytes = try_buffer(buffer.len(), NO_MEMORY)?;
        buffer.copy_to(&mut bytes);
        self.real().register_program_index_map_info(&bytes, count)?;

        let (infos, _) = bytes.as_chunks::<{ size_of::<ProgramIndexMapInfo>() }>();
        let infos = infos
            .iter()
            .map(|info| bytemuck::pod_read_unaligned::<ProgramIndexMapInfo>(info));
        let mut map = PROGRAM_INDEX_MAP.lock();
        map.clear();
        map.extend(infos.take(usize::try_from(count).unwrap_or(0)));
        Ok(())
    }
}
