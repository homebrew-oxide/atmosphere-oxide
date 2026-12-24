// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Opens the SD card with a running service manager and a small `fsp-srv`. The service manager is a
//! static, so there is only one test.

#[path = "../../ams-fssrv-adapters/tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ams_cfg::{REQUIRED_SERVICES, SdCard};
use ams_cfg_console::RemoteSdCard;
use ams_fs::{CreateOption, FileSystem, PathBuf};
use ams_fssrv_adapters::{FileSystemInterfaceAdapter, FileSystemObjectPools};
use ams_fssrv_sf::{FILE_SYSTEM_PROXY_SERVICE_NAME, IFileSystem};
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_results::{Result, fs};
use ams_sf::{ClientProcessId, Object, ObjectPool, interface};
use ams_sm::{Manager, ServiceManager, ServiceName};
use ams_svc_user::OwnedHandle;
use ams_svc_user::simulation::{self, PROCESS_ID};
use common::{RunningServer, Tree, shared};

interface! {
    /// The commands of `fsp-srv` that the test needs.
    trait IProxy(0) => ProxyClient {
        [1] fn set_current_process(&self, client: ClientProcessId) -> Result;
        [18] fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>>;
    }
}

static POOLS: FileSystemObjectPools<8, 1> = FileSystemObjectPools::new();
static FILE_SYSTEMS: ObjectPool<FileSystemInterfaceAdapter, 2> = ObjectPool::new();
static OPENED: AtomicU32 = AtomicU32::new(0);

struct Proxy(Arc<Tree>);

impl IProxy for Proxy {
    fn set_current_process(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>> {
        OPENED.fetch_add(1, Ordering::Relaxed);
        let adapter = FileSystemInterfaceAdapter::new(self.0.clone(), &POOLS);
        FILE_SYSTEMS
            .insert(adapter)
            .ok_or(fs::ALLOCATION_MEMORY_FAILED.into())
    }
}

fn spawn(main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = shared(ThreadStorage::<0x4000>::new());
    let options = ThreadOptions::new("test", 16);
    storage.spawn(&options, main).unwrap()
}

fn start_service_manager() -> &'static ServiceManager {
    ams_sm_server::initialize(PROCESS_ID..=PROCESS_ID);
    for worker in 0..ams_sm_server::WORKERS {
        // The service manager never ends, and nor do its threads.
        drop(spawn(move || ams_sm_server::run(worker)));
    }
    let services = shared(ServiceManager::open().unwrap());
    // Until then nobody gets a session of `fsp-srv`.
    let manager = Manager::open(services).unwrap();
    manager.end_initial_defers().unwrap();
    services
}

#[test]
fn opens_when_the_services_are_there() {
    simulation::run(|| {
        let services = start_service_manager();
        let register = |name: ServiceName| -> OwnedHandle {
            services.register_service(name, 1, false).unwrap()
        };

        let tree = Tree::new();
        for path in ["/atmosphere", "/atmosphere/flags"] {
            let path = PathBuf::fixed(format_args!("{path}")).unwrap();
            tree.create_directory(path.as_path()).unwrap();
        }
        let path = PathBuf::fixed(format_args!("/atmosphere/flags/example.flag")).unwrap();
        tree.create_file(path.as_path(), 0, CreateOption::empty())
            .unwrap();

        let server = RunningServer::start();
        let proxy = Object::<dyn IProxy>::from_static(shared(Proxy(Arc::new(tree))));
        let port = register(FILE_SYSTEM_PROXY_SERVICE_NAME);
        server.manager.register_object(port, proxy);

        let sd_card = SdCard::new(RemoteSdCard::new(services));
        // This one waits, so it has a session of its own.
        let waiting = spawn(|| {
            let services = ServiceManager::open().unwrap();
            let sd_card = SdCard::new(RemoteSdCard::new(services));
            let file_system = sd_card.wait_initialized();
            let path = PathBuf::fixed(format_args!("/atmosphere")).unwrap();
            assert!(file_system.entry_type(path.as_path()).is_ok());
        });

        let mut ports = Vec::new();
        for name in REQUIRED_SERVICES {
            assert!(!sd_card.is_initialized());
            assert!(!sd_card.has_global_flag("example"));
            assert_eq!(OPENED.load(Ordering::Relaxed), 0);
            ports.push(register(name));
        }
        waiting.join();

        assert!(sd_card.has_global_flag("example"));
        assert!(!sd_card.has_global_flag("other"));
        assert_eq!(sd_card.delete_global_flag("example"), Ok(()));
        assert!(!sd_card.has_global_flag("example"));
        // Both values opened the card once.
        assert_eq!(OPENED.load(Ordering::Relaxed), 2);

        drop(sd_card);
        assert!(FILE_SYSTEMS.is_empty());
    });
}
