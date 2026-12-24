// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The services with clients on simulated ports.

#[path = "../../ams-fssrv-adapters/tests/common/mod.rs"]
mod common;

use std::sync::{Arc, Mutex};

use ams_common::TargetFirmware;
use ams_fs::*;
use ams_fs_client::RemoteFileSystem;
use ams_fssrv::access_control::{AccessControlBits, set_debug_flag_enabled};
use ams_fssrv::*;
use ams_fssrv_sf::{
    FileSystemProxyClient, FileSystemProxyForLoaderClient, IFileSystemProxy, ProgramRegistryClient,
};
use ams_ncm_types::{ProgramId, StorageId};
use ams_os::set_target_firmware;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{Result, fs};
use ams_sf::{Object, SendProcessId, Session};
use ams_svc_user::{Handle, connect_to_port, create_port, process_id, simulation};
use common::{RunningServer, Tree, shared};

type Requests = Mutex<Vec<(String, bool)>>;

/// Remembers which directories somebody opened.
struct Computer {
    tree: Arc<Tree>,
    requests: Requests,
}

impl HostFileSystemCreator for Computer {
    fn create(
        &self,
        path: ams_fs::Path<'_>,
        is_case_sensitive: bool,
    ) -> Result<Arc<dyn FileSystem>> {
        let request = (path.to_string(), is_case_sensitive);
        self.requests.lock().unwrap().push(request);
        Ok(self.tree.clone())
    }
}

fn message_path(path: &str) -> ams_fssrv_sf::Path {
    ams_fssrv_sf::Path::new(path.as_bytes()).unwrap()
}

const DATA: [u32; 7] = [1, 0b101, 0, 0x1C, 0, 0x1C, 0];
const DESCRIPTOR: [u32; 11] = [1, 0b110, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// One test, because the server is a static.
#[test]
fn clients_use_the_services() {
    simulation::run(|| {
        set_target_firmware(TargetFirmware::V13_2_1);
        let own_id = process_id(Handle::CURRENT_PROCESS).unwrap();
        let registry = shared(ProgramRegistry::new(own_id..=own_id));
        let computer = shared(Computer {
            tree: Arc::new(Tree::new()),
            requests: Mutex::default(),
        });

        let ports = [59, 1, 1].map(|sessions| create_port(sessions, false, None).unwrap());
        let (servers, clients): (Vec<_>, Vec<_>) = ports.into_iter().unzip();
        server::register_ports(
            servers.try_into().unwrap(),
            shared(FileSystemProxy::new(Some(computer))),
            shared(ProgramRegistryService::new(registry)),
        );
        let storage = shared(ThreadStorage::<0x10000>::new());
        let options = ThreadOptions::new("server", 16);
        let thread = storage.spawn(&options, || server::MANAGER.run()).unwrap();
        let connect = |service: usize| {
            let session = connect_to_port(clients[service].raw()).unwrap();
            Session::new(session).unwrap()
        };

        use_proxy(&connect(0).into(), computer);
        use_registry(&connect(1).into(), registry);
        use_loader(&connect(2).into());
        refuse_second_clients(connect);

        server::MANAGER.request_stop();
        thread.join();
        set_target_firmware(TargetFirmware::CURRENT);
    });
}

fn use_proxy(client: &FileSystemProxyClient<Session>, computer: &Computer) {
    client.set_current_process(SendProcessId).unwrap();

    let option = MountHostOption::PSEUDO_CASE_SENSITIVE;
    let open = |path| {
        let path = message_path(path);
        client.open_host_file_system_with_option(&path, option)
    };
    for path in [
        "C:/directory/../other",
        r"\\computer\share\directory",
        "//computer/share",
    ] {
        open(path).unwrap();
    }
    let requests = ["C:/other", r"\\computer\share/directory", "/computer/share"];
    let requests = requests.map(|path| (path.to_owned(), true));
    assert_eq!(*computer.requests.lock().unwrap(), requests);
    let outside = open("../other").err();
    assert_eq!(outside, Some(fs::DIRECTORY_UNOBTAINABLE));

    // Without a directory, the client names a drive in each path.
    computer.requests.lock().unwrap().clear();
    let everything = client.open_host_file_system(&message_path("")).unwrap();
    let everything = RemoteFileSystem::from(everything.unwrap());
    let requests = computer.requests.lock().unwrap().clone();
    assert_eq!(requests, [(String::new(), false)]);
    let missing = Path::from_static("/missing");
    assert_eq!(
        everything.entry_type(missing).err(),
        Some(fs::PATH_NOT_FOUND)
    );

    for result in [
        client.open_sd_card_file_system().map(drop),
        client.is_ex_fat_supported().map(drop),
        client.disable_auto_save_data_creation(),
    ] {
        assert_eq!(result, Err(fs::NOT_IMPLEMENTED));
    }
}

fn use_registry(client: &ProgramRegistryClient<Session>, registry: &ProgramRegistry) {
    let program_id = ProgramId(0x0100_0000_0000_1000);
    let storage_id = StorageId::BUILT_IN_SYSTEM;
    let data: &[u8] = bytemuck::bytes_of(&DATA);
    let descriptor: &[u8] = bytemuck::bytes_of(&DESCRIPTOR);
    let register = |process_id, data_size, descriptor_size| {
        client.register_program(
            process_id,
            program_id,
            storage_id,
            data,
            data_size,
            descriptor,
            descriptor_size,
        )
    };

    // The service does not know the client before its first request.
    assert_eq!(
        register(1000, 0x1C, 0x2C),
        Err(fs::PERMISSION_DENIED.into())
    );
    let result = client.unregister_program(1000);
    assert_eq!(result, Err(fs::PERMISSION_DENIED.into()));
    client.set_current_process(SendProcessId).unwrap();

    for (data_size, descriptor_size) in [(0x1D, 0x2C), (0x1C, 0x2D), (-1, 0x2C), (0x1C, -1)] {
        let result = register(1000, data_size, descriptor_size);
        assert_eq!(result, Err(fs::INVALID_SIZE));
    }
    register(1000, 0x1C, 0x2C).unwrap();
    assert_eq!(register(1000, 0, 0), Err(fs::INVALID_ARGUMENT.into()));
    register(1001, 0, 0).unwrap();

    let info = registry.by_process_id(1000).unwrap();
    assert_eq!((info.process_id, info.program_id), (1000, program_id));
    assert_eq!(info.storage_id, storage_id);
    assert_eq!(info.access_control.bits(), AccessControlBits::CALIBRATION);
    let info = registry.by_program_id(program_id).unwrap();
    assert_eq!(info.process_id, 1000);
    let info = registry.by_process_id(1001).unwrap();
    assert_eq!(info.access_control.bits(), AccessControlBits::empty());

    client.unregister_program(1000).unwrap();
    let result = client.unregister_program(1000);
    assert_eq!(result, Err(fs::INVALID_ARGUMENT.into()));
    let info = registry.by_program_id(program_id).unwrap();
    assert_eq!(info.process_id, 1001);
    for error in [
        registry.by_process_id(1000).err(),
        registry.by_program_id(ProgramId(1)).err(),
    ] {
        assert_eq!(error, Some(fs::PROGRAM_INFO_NOT_FOUND));
    }

    // The kernel started this process.
    let own_id = process_id(Handle::CURRENT_PROCESS).unwrap();
    assert!(registry.is_initial_process(own_id));
    let info = registry.by_process_id(own_id).unwrap();
    assert_eq!(
        info.access_control.bits(),
        AccessControlBits::FULL_PERMISSION
    );
    assert_eq!(info.program_id, ProgramId::INVALID);

    let result = client.set_enabled_program_verification(true);
    assert_eq!(result, Err(fs::NOT_IMPLEMENTED));
    set_debug_flag_enabled(false);
}

fn use_loader(client: &FileSystemProxyForLoaderClient<Session>) {
    client.set_current_process(SendProcessId).unwrap();
    let result = client.is_archived_program(1);
    assert_eq!(result, Err(fs::NOT_IMPLEMENTED));
}

fn refuse_second_clients(connect: impl Fn(usize) -> Session) {
    let registry = ProgramRegistryClient::from(connect(1));
    let loader = FileSystemProxyForLoaderClient::from(connect(2));
    for result in [
        registry.set_current_process(SendProcessId),
        registry.unregister_program(1),
        registry.set_enabled_program_verification(true),
        loader.set_current_process(SendProcessId),
        loader.is_archived_program(1).map(drop),
    ] {
        assert_eq!(result, Err(fs::PORT_ACCEPTABLE_COUNT_LIMITED));
    }
}

#[test]
fn computers_are_not_allowed_by_default() {
    static PROXY: FileSystemProxy = FileSystemProxy::new(None);

    simulation::run(|| {
        let server = RunningServer::start();
        let object = Object::<dyn IFileSystemProxy>::from_static(&PROXY);
        let session = Session::new(server.manager.connect(object).unwrap()).unwrap();
        let client = FileSystemProxyClient::from(session);
        let result = client.open_host_file_system(&message_path("C:/"));
        let expected = fs::PERMISSION_DENIED_FOR_CREATE_HOST_FILE_SYSTEM;
        assert_eq!(result.err(), Some(expected));
        let result = client.open_host_file_system(&message_path("../a"));
        assert_eq!(result.err(), Some(fs::DIRECTORY_UNOBTAINABLE));
    });
}
