// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Uses the service `fsp-srv` with several sessions.

#[path = "../../ams-fssrv-adapters/tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ams_fs::*;
use ams_fs_client::{RemoteFileSystem, file_system_proxy, initialize_with_session};
use ams_fssrv_adapters::{FileSystemInterfaceAdapter, FileSystemObjectPools};
use ams_fssrv_sf::{IFileSystem, Path as EncodedPath};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{Result, fs};
use ams_sf::{ClientProcessId, Object, ObjectPool, interface};
use ams_svc_user::simulation;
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

struct Proxy {
    tree: Arc<Tree>,
    process_id: Arc<AtomicU32>,
}

impl IProxy for Proxy {
    fn set_current_process(&self, client: ClientProcessId) -> Result {
        self.process_id.store(client.0 as u32, Ordering::Relaxed);
        Ok(())
    }

    fn open_sd_card_file_system(&self) -> Result<Object<dyn IFileSystem>> {
        let adapter = FileSystemInterfaceAdapter::new(self.tree.clone(), &POOLS);
        FILE_SYSTEMS
            .insert(adapter)
            .ok_or(fs::ALLOCATION_MEMORY_FAILED.into())
    }
}

#[test]
fn threads_share_the_sessions() {
    simulation::run(|| {
        let server = RunningServer::start();
        let process_id = Arc::new(AtomicU32::new(0));
        let proxy = Proxy {
            tree: Arc::new(Tree::new()),
            process_id: process_id.clone(),
        };
        let object = Object::<dyn IProxy>::from_static(shared(proxy));
        let session = server.manager.connect(object).unwrap();
        initialize_with_session(session, 3).unwrap();
        assert_eq!(
            u64::from(process_id.load(Ordering::Relaxed)),
            simulation::PROCESS_ID
        );

        let client = file_system_proxy().open_sd_card_file_system().unwrap();
        let file_system = Arc::new(RemoteFileSystem::from(client.unwrap()));
        let threads: Vec<_> = (0..4)
            .map(|index| {
                let file_system = file_system.clone();
                let storage = shared(ThreadStorage::<0x10000>::new());
                let options = ThreadOptions::new("client", 16);
                let work = move || {
                    let name = PathBuf::fixed(format_args!("/{index}")).unwrap();
                    let name = name.as_path();
                    let option = CreateOption::empty();
                    file_system.create_file(name, 0, option).unwrap();
                    for round in 0..50_u8 {
                        let file = file_system.open_file(name, OpenMode::ALL).unwrap();
                        let data = [index, round];
                        let offset = i64::from(round) * 2;
                        file.write(offset, &data, WriteOption::empty()).unwrap();
                        let mut buffer = [0; 2];
                        file.read(offset, &mut buffer, ReadOption::empty()).unwrap();
                        assert_eq!(buffer, data);
                    }
                };
                storage.spawn(&options, work).unwrap()
            })
            .collect();
        for thread in threads {
            thread.join();
        }

        // The service has dropped every file, and drops the file system now.
        drop(file_system);
        assert!(FILE_SYSTEMS.is_empty());
        let paths = [EncodedPath::from_static("/3")];
        let client = file_system_proxy().open_sd_card_file_system().unwrap();
        assert_eq!(
            client.unwrap().entry_type(&paths[0]),
            Ok(DirectoryEntryType::FILE)
        );
    });
}
