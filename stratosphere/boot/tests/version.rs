// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The exact version goes from the files of the system to the secure monitor.

use std::sync::{Arc, Mutex};

use ams_boot::set_exact_version;
use ams_fs::MemoryStorage;
use ams_fssrv_adapters::StorageInterfaceAdapter;
use ams_fssrv_sf::IStorage;
use ams_ncm_types::{DataId, StorageId, SystemDataId};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{Result, fs, ncm, spl};
use ams_sf::{ClientProcessId, Object, ObjectPool, ServerManager, Session, interface};
use ams_smc::Function;
use ams_spl::smc::{Registers, SecureMonitor};
use ams_spl::{IGeneralInterface, KeySource, Spl};
use ams_spl_server::{EngineMemory, KeySources, Platform, SecureMonitorManager, Service};
use ams_svc::MemoryPermission;
use ams_svc_user::simulation;

const API_VERSION: u64 = 65000;
const BUSY: u64 = 3;

/// What the services did, in this order.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn push(&self, line: impl Into<String>) {
        self.0.lock().unwrap().push(line.into());
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

interface! {
    /// The commands of `fsp-srv` that this needs.
    trait IProxy(0) => ProxyClient {
        [1] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [202] fn open_data_storage_by_data_id(&self, data_id: DataId, storage_id: StorageId)
            -> Result<Object<dyn IStorage>>;
    }
}

struct Proxy {
    log: Log,
    data: Mutex<Vec<u8>>,
    storages: &'static ObjectPool<StorageInterfaceAdapter, 1>,
}

impl IProxy for Proxy {
    fn set_current_process(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn open_data_storage_by_data_id(
        &self,
        data_id: DataId,
        storage_id: StorageId,
    ) -> Result<Object<dyn IStorage>> {
        self.log.push(format!("open {:#x}", data_id.0));
        if data_id != SystemDataId::SYSTEM_VERSION.into()
            || storage_id != StorageId::BUILT_IN_SYSTEM
        {
            return Err(ncm::CONTENT_META_NOT_FOUND);
        }
        let image = MemoryStorage::new(self.data.lock().unwrap().clone());
        self.storages
            .insert(StorageInterfaceAdapter::new(Arc::new(image)))
            .ok_or(fs::ALLOCATION_MEMORY_FAILED.into())
    }
}

/// Accepts the version once, like the real one.
struct Monitor {
    log: Log,
    version: Mutex<Option<u64>>,
}

impl SecureMonitor for Monitor {
    #[allow(unsafe_code)]
    unsafe fn call(&self, registers: &mut Registers) {
        let [function, item, address, value, ..] = *registers;
        assert_eq!(Function(function as u32), Function::SET_CONFIG);
        assert_eq!((item, address), (API_VERSION, 0));
        self.log.push(format!("set {value:#x}"));
        let mut version = self.version.lock().unwrap();
        *registers = [0; 8];
        match *version {
            Some(_) => registers[0] = BUSY,
            None => *version = Some(value),
        }
    }
}

impl Platform for &'static Monitor {
    type EngineMemory = Self;

    fn attach_engine(&self) -> Self {
        unreachable!("the version does not need the engine")
    }

    fn update_target_firmware(&self) {
        self.log.push("spl asks again");
    }
}

#[allow(unsafe_code)]
impl EngineMemory for &'static Monitor {
    unsafe fn map(&self, _: usize, _: usize, _: u32, _: MemoryPermission) {
        unreachable!()
    }

    unsafe fn unmap(&self, _: usize, _: usize, _: u32) {
        unreachable!()
    }
}

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// Makes the data with a version. The texts after the numbers do not matter.
fn version_data(numbers: [u8; 3]) -> Vec<u8> {
    let mut file = vec![0xEE; 0x100];
    file[..3].copy_from_slice(&numbers);
    let mut files = ams_pack::romfs::Tree::default();
    files.add_file("file", file);
    files.build().unwrap()
}

#[test]
fn the_version_of_the_files_reaches_the_secure_monitor() {
    simulation::run(|| {
        let log = Log::default();
        let proxy = shared(Proxy {
            log: log.clone(),
            data: Mutex::new(version_data([19, 0, 1])),
            storages: shared(ObjectPool::new()),
        });
        let monitor: &'static Monitor = shared(Monitor {
            log: log.clone(),
            version: Mutex::new(None),
        });
        let sources = KeySources {
            key_generation: KeySource([0; 16]),
            aes_key_decryption: KeySource([0; 16]),
        };
        let manager = shared(SecureMonitorManager::new(monitor, sources));
        let service = shared(Service::new(manager));

        let server: &'static ServerManager<0, 4, 0x100, 1, 4> = shared(ServerManager::new());
        let storage = shared(ThreadStorage::<0x8000>::new());
        let thread = storage.spawn(&ThreadOptions::new("server", 16), || server.run());
        let session = server.connect(Object::<dyn IProxy>::from_static(proxy));
        ams_fs_client::set_enabled_auto_abort(false);
        ams_fs_client::initialize_with_session(session.unwrap(), 1).unwrap();
        let session = server.connect(Object::<dyn IGeneralInterface>::from_static(service));
        let spl = Spl::from_session(Session::new(session.unwrap()).unwrap());

        set_exact_version(&spl).unwrap();
        assert_eq!(
            log.take(),
            ["open 0x100000000000809", "set 0x13000100", "spl asks again"]
        );
        assert_eq!(*monitor.version.lock().unwrap(), Some(0x1300_0100));

        // Nobody can set another version later.
        assert_eq!(set_exact_version(&spl), Err(spl::SECURE_MONITOR_BUSY));
        assert_eq!(log.take(), ["open 0x100000000000809", "set 0x13000100"]);

        // Without a version nothing reaches the monitor.
        *proxy.data.lock().unwrap() = ams_pack::romfs::Tree::default().build().unwrap();
        assert_eq!(set_exact_version(&spl), Err(fs::PATH_NOT_FOUND));
        assert_eq!(log.take(), ["open 0x100000000000809"]);

        drop(spl);
        server.request_stop();
        thread.unwrap().join();
    });
}
