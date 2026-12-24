// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console with a fake `fsp-srv`, and the module in front of it.

#![allow(dead_code, reason = "not every test uses everything")]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ams_fs::*;
use ams_fs_mitm::{Configuration, MODULE};
use ams_fs_mock::MockFileSystem;
use ams_fssrv_adapters::*;
use ams_fssrv_sf::{IFileSystem, IStorage, IStorageForBatchRead, Path as EncodedPath};
use ams_fssystem::{BUFFER_POOL_ALIGNMENT, initialize_buffer_pool};
use ams_memlet::IMemletService;
use ams_mitm_core::{initialization, run_modules, set_up, wait_initialized};
use ams_mitm_mock::{KEY_SOURCES, MockConsole};
use ams_ncm_types::{DataId, ProgramId, ProgramLocation, StorageId};
use ams_os::Mutex;
use ams_os::memory::SharedMemory;
use ams_pm::{IInformationInterface, ResourceLimitValue};
use ams_results::{Error, Result, fs, pm};
use ams_sf::*;
use ams_sm::{MitmProcessInfo, OverrideFlags, OverrideStatus, ServiceManager, ServiceName};
use ams_sm_mock::{MockServices, spawn};
use ams_svc::MemoryPermission;

pub const NAME: ServiceName = ServiceName::new("fsp-srv");

/// The process that the fake `pm:info` knows as homebrew.
pub const HBL_PROCESS: u64 = 0x99;

pub static MANAGER: MockServices = MockServices::new();

interface! {
    /// The commands of `fsp-srv` that the module changes, and some that it does not.
    pub trait IReal(0) => RealClient {
        [1] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [7] fn open_file_system_with_patch(
            &self,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        [8] fn open_file_system_with_id_obsolete(
            &self,
            path: InStruct<'_, EncodedPath>,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        [10] fn open_file_system_with_id(
            &self,
            path: InStruct<'_, EncodedPath>,
            attributes: ContentAttributes,
            program_id: ProgramId,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IFileSystem>>;
        [12] fn open_bis_storage(&self, id: BisPartitionId) -> Result<Object<dyn IStorage>>;
        [18] fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>>;
        [51] fn open_save_data_file_system(
            &self,
            space_id: SaveDataSpaceId,
            attribute: SaveDataAttribute,
        ) -> Result<Object<dyn IFileSystem>>;
        [200] fn open_data_storage_by_current_process(&self) -> Result<Object<dyn IStorage>>;
        [201] fn open_data_storage_by_program_id(&self, program_id: ProgramId)
            -> Result<Object<dyn IStorage>>;
        [202] fn open_data_storage_by_data_id(&self, data_id: DataId, storage_id: StorageId)
            -> Result<Object<dyn IStorage>>;
        [205] fn open_data_storage_with_program_index(&self, index: u8)
            -> Result<Object<dyn IStorage>>;
        [206] fn open_data_storage_by_path(
            &self,
            path: InStruct<'_, EncodedPath>,
            attributes: ContentAttributes,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IStorage>>;
        [210] fn open_data_storage_by_current_process_for_batch_read(&self)
            -> Result<Object<dyn IStorageForBatchRead>>;
        [211] fn open_data_storage_by_program_id_for_batch_read(&self, program_id: ProgramId)
            -> Result<Object<dyn IStorageForBatchRead>>;
        [212] fn open_data_storage_with_program_index_for_batch_read(&self, index: u8)
            -> Result<Object<dyn IStorageForBatchRead>>;
        [213] fn open_data_storage_by_path_for_batch_read(
            &self,
            path: InStruct<'_, EncodedPath>,
            attributes: ContentAttributes,
            fs_type: FileSystemProxyType,
        ) -> Result<Object<dyn IStorageForBatchRead>>;
        [810] fn register_program_index_map_info(&self, buffer: InBuffer<'_>, count: i32)
            -> Result;
        [1005] fn global_access_log_mode(&self) -> Result<u32>;
    }
}

/// The real service. Whatever a client opens by itself belongs to [`Real::PROGRAM`].
pub struct Real {
    /// The RomFS images of programs and data.
    pub images: BTreeMap<u64, Vec<u8>>,
    pub partitions: BTreeMap<u32, Arc<MemoryStorage<Vec<u8>>>>,
    pub sd_card: MockFileSystem,
    pub save_data: MockFileSystem,
    /// The web pages of all programs.
    pub manual: MockFileSystem,
    /// What every command returns instead of its result.
    pub failure: Mutex<Option<Error>>,
    state: Mutex<State>,
    storages: ObjectPool<StorageInterfaceAdapter, 0x20>,
    batch_storages: ObjectPool<Batch, 0x20>,
    file_systems: ObjectPool<FileSystemInterfaceAdapter, 0x20>,
    pools: FileSystemObjectPools<0x500, 0x200>,
}

#[derive(Default)]
struct State {
    calls: Vec<u32>,
    index_map: Vec<u8>,
}

impl Real {
    pub const PROGRAM: ProgramId = ProgramId(0x0100_0000_0001_2000);

    pub fn new(sd_card: MockFileSystem) -> Self {
        Self {
            images: BTreeMap::new(),
            partitions: BTreeMap::new(),
            sd_card,
            save_data: MockFileSystem::new(),
            manual: MockFileSystem::new(),
            failure: Mutex::new(None),
            state: Mutex::default(),
            storages: ObjectPool::new(),
            batch_storages: ObjectPool::new(),
            file_systems: ObjectPool::new(),
            pools: FileSystemObjectPools::new(),
        }
    }

    /// Returns the commands that arrived since the last call.
    pub fn take_calls(&self) -> Vec<u32> {
        std::mem::take(&mut self.state.lock().calls)
    }

    pub fn index_map(&self) -> Vec<u8> {
        self.state.lock().index_map.clone()
    }

    /// Returns how many objects clients have open, without files and directories.
    pub fn open_objects(&self) -> usize {
        self.storages.len() + self.batch_storages.len() + self.file_systems.len()
    }

    fn call(&self, command: u32) -> Result {
        self.state.lock().calls.push(command);
        self.failure.lock().map_or(Ok(()), Err)
    }

    fn image(&self, id: u64) -> Result<Arc<MemoryStorage<Vec<u8>>>> {
        let image = self.images.get(&id).ok_or(fs::TARGET_NOT_FOUND)?;
        Ok(Arc::new(MemoryStorage::new(image.clone())))
    }

    fn storage(&'static self, storage: Arc<dyn Storage>) -> Result<Object<dyn IStorage>> {
        let object = self.storages.insert(StorageInterfaceAdapter::new(storage));
        Ok(object.expect("too many storages"))
    }

    fn batch_storage(&'static self, id: u64) -> Result<Object<dyn IStorageForBatchRead>> {
        let adapter = Batch(StorageInterfaceAdapter::new(self.image(id)?));
        let object = self.batch_storages.insert(adapter);
        Ok(object.expect("too many storages"))
    }

    fn file_system(&'static self, base: &MockFileSystem) -> Result<Object<dyn IFileSystem>> {
        let adapter = FileSystemInterfaceAdapter::new(Arc::new(base.clone()), &self.pools);
        let object = self.file_systems.insert(adapter);
        Ok(object.expect("too many file systems"))
    }
}

/// An image that shows that a batch read came through, which the usual adapter never does.
struct Batch(StorageInterfaceAdapter);

impl IStorageForBatchRead for Batch {
    fn read(&self, offset: i64, buffer: OutNonSecureBuffer<'_>, size: i64) -> Result {
        self.0.read(offset, buffer, size)
    }

    fn write(&self, offset: i64, buffer: InNonSecureBuffer<'_>, size: i64) -> Result {
        self.0.write(offset, buffer, size)
    }

    fn flush(&self) -> Result {
        self.0.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        self.0.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.0.size()
    }

    fn operate_range(
        &self,
        operation: OperationId,
        offset: i64,
        size: i64,
    ) -> Result<QueryRangeInfo> {
        self.0.operate_range(operation, offset, size)
    }

    fn batch_read(
        &self,
        mut output0: OutNonSecureBuffer<'_>,
        _: OutNonSecureBuffer<'_>,
        _: OutNonSecureBuffer<'_>,
        _: OutNonSecureBuffer<'_>,
        _: OutNonSecureBuffer<'_>,
        _: OutNonSecureBuffer<'_>,
        mut output6: OutNonSecureBuffer<'_>,
        input: InBuffer<'_>,
    ) -> Result {
        let mut bytes = [0; 4];
        input.copy_to(&mut bytes);
        output0.copy_from(&bytes);
        output6.copy_from(&bytes[..2]);
        Ok(())
    }
}

/// The service as an object, which needs the reference to make others.
struct RealObject(&'static Real);

impl IReal for RealObject {
    fn set_current_process(&self, _: ClientProcessId) -> Result {
        self.0.call(1)
    }

    fn open_file_system_with_patch(
        &self,
        _: ProgramId,
        _: FileSystemProxyType,
    ) -> Result<Object<dyn IFileSystem>> {
        self.0.call(7)?;
        self.0.file_system(&self.0.manual)
    }

    fn open_file_system_with_id_obsolete(
        &self,
        path: InStruct<'_, EncodedPath>,
        _: ProgramId,
        _: FileSystemProxyType,
    ) -> Result<Object<dyn IFileSystem>> {
        assert!(path.read() == EncodedPath::from_static(CONTENT_PATH));
        self.0.call(8)?;
        self.0.file_system(&self.0.manual)
    }

    fn open_file_system_with_id(
        &self,
        path: InStruct<'_, EncodedPath>,
        _: ContentAttributes,
        _: ProgramId,
        _: FileSystemProxyType,
    ) -> Result<Object<dyn IFileSystem>> {
        assert!(path.read() == EncodedPath::from_static(CONTENT_PATH));
        self.0.call(10)?;
        self.0.file_system(&self.0.manual)
    }

    fn open_bis_storage(&self, id: BisPartitionId) -> Result<Object<dyn IStorage>> {
        self.0.call(12)?;
        let partition = self.0.partitions.get(&id.0).ok_or(fs::INVALID_ARGUMENT)?;
        self.0.storage(partition.clone())
    }

    fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>> {
        self.0.call(18)?;
        self.0.file_system(&self.0.sd_card)
    }

    fn open_save_data_file_system(
        &self,
        _: SaveDataSpaceId,
        _: SaveDataAttribute,
    ) -> Result<Object<dyn IFileSystem>> {
        self.0.call(51)?;
        self.0.file_system(&self.0.save_data)
    }

    fn open_data_storage_by_current_process(&self) -> Result<Object<dyn IStorage>> {
        self.0.call(200)?;
        self.0.storage(self.0.image(Real::PROGRAM.0)?)
    }

    fn open_data_storage_by_program_id(&self, id: ProgramId) -> Result<Object<dyn IStorage>> {
        self.0.call(201)?;
        self.0.storage(self.0.image(id.0)?)
    }

    fn open_data_storage_by_data_id(
        &self,
        id: DataId,
        storage_id: StorageId,
    ) -> Result<Object<dyn IStorage>> {
        assert_eq!(storage_id, StorageId::BUILT_IN_SYSTEM);
        self.0.call(202)?;
        self.0.storage(self.0.image(id.0)?)
    }

    fn open_data_storage_with_program_index(&self, index: u8) -> Result<Object<dyn IStorage>> {
        self.0.call(205)?;
        self.0
            .storage(self.0.image(Real::PROGRAM.0 + u64::from(index))?)
    }

    fn open_data_storage_by_path(
        &self,
        _: InStruct<'_, EncodedPath>,
        _: ContentAttributes,
        _: FileSystemProxyType,
    ) -> Result<Object<dyn IStorage>> {
        self.0.call(206)?;
        self.0.storage(self.0.image(Real::PROGRAM.0)?)
    }

    fn open_data_storage_by_current_process_for_batch_read(
        &self,
    ) -> Result<Object<dyn IStorageForBatchRead>> {
        self.0.call(210)?;
        self.0.batch_storage(Real::PROGRAM.0)
    }

    fn open_data_storage_by_program_id_for_batch_read(
        &self,
        id: ProgramId,
    ) -> Result<Object<dyn IStorageForBatchRead>> {
        self.0.call(211)?;
        self.0.batch_storage(id.0)
    }

    fn open_data_storage_with_program_index_for_batch_read(
        &self,
        index: u8,
    ) -> Result<Object<dyn IStorageForBatchRead>> {
        self.0.call(212)?;
        self.0.batch_storage(Real::PROGRAM.0 + u64::from(index))
    }

    fn open_data_storage_by_path_for_batch_read(
        &self,
        _: InStruct<'_, EncodedPath>,
        _: ContentAttributes,
        _: FileSystemProxyType,
    ) -> Result<Object<dyn IStorageForBatchRead>> {
        self.0.call(213)?;
        self.0.batch_storage(Real::PROGRAM.0)
    }

    fn register_program_index_map_info(&self, buffer: InBuffer<'_>, _count: i32) -> Result {
        self.0.call(810)?;
        let mut bytes = vec![0; buffer.len()];
        buffer.copy_to(&mut bytes);
        self.0.state.lock().index_map = bytes;
        Ok(())
    }

    fn global_access_log_mode(&self) -> Result<u32> {
        self.0.call(1005)?;
        Ok(5)
    }
}

/// The path that clients of the test ask for.
pub const CONTENT_PATH: &str = "@SystemContent://registered/abc.nca";

/// Says that one process is homebrew.
struct Information {
    homebrew: ProgramId,
}

impl IInformationInterface for Information {
    fn get_program_id(&self, _: u64) -> Result<ProgramId> {
        Err(pm::PROCESS_NOT_FOUND)
    }

    fn get_applet_resource_limit_current_value(&self) -> Result<ResourceLimitValue> {
        Err(pm::PROCESS_NOT_FOUND)
    }

    fn get_applet_resource_limit_peak_value(&self) -> Result<ResourceLimitValue> {
        Err(pm::PROCESS_NOT_FOUND)
    }

    fn get_process_id(&self, program_id: ProgramId) -> Result<u64> {
        match program_id == self.homebrew {
            true => Ok(HBL_PROCESS),
            false => Err(pm::PROCESS_NOT_FOUND),
        }
    }

    fn has_launched_boot_program(&self, _: ProgramId) -> Result<bool> {
        Ok(true)
    }

    fn get_process_info(&self, process_id: u64) -> Result<(ProgramLocation, OverrideStatus)> {
        assert_eq!(process_id, HBL_PROCESS);
        let location = ProgramLocation::new(self.homebrew, StorageId::BUILT_IN_USER);
        Ok((location, status(OverrideFlags::HBL)))
    }
}

/// Lends less memory than clients want.
struct Memlet;

/// How often somebody got memory of the applets.
pub static APPLET_LOANS: AtomicUsize = AtomicUsize::new(0);

pub const MEMLET_SIZE: usize = 4 << 20;

impl IMemletService for Memlet {
    fn create_applet_shared_memory(&self, desired_size: u64) -> Result<(u64, OutMoveHandle)> {
        assert_eq!(desired_size, 32 << 20);
        let permission = MemoryPermission::READ_WRITE;
        let memory = SharedMemory::create(MEMLET_SIZE, permission, permission)?;
        APPLET_LOANS.fetch_add(1, Relaxed);
        Ok((MEMLET_SIZE as u64, memory.into_handle().into()))
    }
}

pub fn status(flags: OverrideFlags) -> OverrideStatus {
    OverrideStatus {
        keys_held: 0,
        flags,
    }
}

/// Makes a client whose program can have its own files.
pub fn client_of(program_id: ProgramId) -> MitmProcessInfo {
    MitmProcessInfo {
        process_id: 0x80,
        program_id: program_id.0,
        override_status: status(OverrideFlags::PROGRAM_SPECIFIC),
    }
}

pub fn homebrew_of(program_id: ProgramId) -> MitmProcessInfo {
    MitmProcessInfo {
        override_status: status(OverrideFlags::HBL),
        ..client_of(program_id)
    }
}

pub fn connect(client: MitmProcessInfo) -> RealClient<Session> {
    MANAGER.connect_as(NAME, client).into()
}

/// Starts the services and the module, and waits until the module can use the SD card.
pub fn start(
    console: &'static MockConsole,
    real: &'static Real,
    homebrew: ProgramId,
    configuration: Configuration,
) {
    const SESSIONS: usize = 0x30;
    // The program has a session with the service that it turns into a domain.
    static SERVER: ServerManager<1, SESSIONS, 0x800, 8, 0x800> = ServerManager::new();
    static INFORMATION_SERVER: ServerManager<1, 4> = ServerManager::new();
    static MEMLET_SERVER: ServerManager<1, 4> = ServerManager::new();

    MANAGER.start();
    let services = ServiceManager::open().unwrap();
    let port = services
        .register_service(NAME, SESSIONS as u32, false)
        .unwrap();
    let object: &'static RealObject = Box::leak(Box::new(RealObject(real)));
    SERVER.register_object(port, Object::<dyn IReal>::from_static(object));
    std::mem::forget(spawn(|| SERVER.run()));

    let information: &'static Information = Box::leak(Box::new(Information { homebrew }));
    let information = Object::<dyn IInformationInterface>::from_static(information);
    MANAGER.serve(
        ServiceName::new("pm:info"),
        &INFORMATION_SERVER,
        information,
    );
    let memlet = Object::<dyn IMemletService>::from_static(&Memlet);
    MANAGER.serve(ams_memlet::SERVICE_NAME, &MEMLET_SERVER, memlet);

    let pool = vec![0; 0x10_0000 + BUFFER_POOL_ALIGNMENT].leak();
    let start = pool.as_ptr().align_offset(BUFFER_POOL_ALIGNMENT);
    initialize_buffer_pool(&mut pool[start..][..0x10_0000]).unwrap();
    ams_fs_mitm::set_up(configuration);
    set_up(console, KEY_SOURCES);
    initialization::start_initialize();
    wait_initialized();
    std::mem::forget(spawn(|| run_modules(&[&MODULE])));
}
