// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

extern crate alloc;

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use ams_fs::{ContentAttributes, FileSystem, FileSystemProxyType};
use ams_fs_client::{
    RemoteFileSystem, file_system_proxy, initialize_for_system, rights_id_and_key_generation,
    set_enabled_auto_abort,
};
use ams_lr::{LocationResolver, LocationResolverManager};
use ams_mem::StaticHeap;
use ams_ncm::meta::{MetaPart, try_read_content_meta};
use ams_ncm::{Path, Platform, RightsId};
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::thread::system::{PGL_MAIN, PGL_PROCESS_CONTROL_TASK};
use ams_os::thread::{self, ThreadStorage};
use ams_os::{KernelEvent, expect_success, target_firmware};
use ams_pgl::{cmif, tipc};
use ams_pgl_server::{Launcher, Setting, ShellService, Subscription, System, limits};
use ams_pm::{LaunchFlags, ProcessEventInfo};
use ams_results::{Result, sf};
use ams_runtime::exosphere::check_api_version;
use ams_runtime::{SystemModule, system_module};
use ams_settings::{ErrorReportSharePermission, SettingsItemKey, SettingsName, SystemSettings};
use ams_sf::{Object, ObjectPool, ServerManager, TargetFirmware, TipcServer};
use ams_sm::{ServiceManager, ServiceName};

/// The sessions with the programs that the launcher uses.
struct Services {
    process_manager: ams_pm::Shell,
    loader: ams_ldr::Shell,
    settings: SystemSettings,
    resolvers: LocationResolverManager,
}

impl Services {
    #[doc(alias = "InitializeSystemModule")]
    fn open(services: &ServiceManager) -> Self {
        initialize_for_system();
        set_enabled_auto_abort(false);
        let opened = Self {
            resolvers: expect_success(LocationResolverManager::new(services)),
            settings: expect_success(SystemSettings::open(services)),
            process_manager: expect_success(ams_pm::Shell::open(services)),
            loader: expect_success(ams_ldr::Shell::open(services)),
        };
        check_api_version();
        opened
    }
}

impl System for Services {
    type HostResolver = LocationResolver;

    fn launch_program(&self, location: ProgramLocation, flags: LaunchFlags) -> Result<u64> {
        self.process_manager.launch_program(location, flags)
    }

    fn terminate_process(&self, process_id: u64) -> Result {
        self.process_manager.terminate_process(process_id)
    }

    fn process_event(&self) -> Result<KernelEvent> {
        self.process_manager.process_event()
    }

    fn process_event_info(&self) -> Result<ProcessEventInfo> {
        self.process_manager.process_event_info()
    }

    fn application_process_id(&self) -> Result<u64> {
        self.process_manager.application_process_id()
    }

    fn process_id(&self, program_id: ProgramId) -> Result<u64> {
        self.process_manager.process_id(program_id)
    }

    fn boost_system_memory_resource_limit(&self, size: u64) -> Result {
        self.process_manager
            .boost_system_memory_resource_limit(size)
    }

    fn boost_application_thread_resource_limit(&self) -> Result {
        self.process_manager
            .boost_application_thread_resource_limit()
    }

    fn boost_system_thread_resource_limit(&self) -> Result {
        self.process_manager.boost_system_thread_resource_limit()
    }

    fn set_program_argument(&self, program_id: ProgramId, argument: &[u8]) -> Result {
        self.loader.set_program_argument(program_id, argument)
    }

    fn setting(&self, setting: Setting) -> Option<bool> {
        let (name, key) = setting.name();
        let (name, key) = (SettingsName::new(name), SettingsItemKey::new(key));
        let mut value = [0];
        let size = expect_success(self.settings.read_item(&name, &key, &mut value));
        (size == value.len()).then_some(value != [0])
    }

    fn is_debug_mode_enabled(&self) -> bool {
        expect_success(self.settings.is_debug_mode_enabled())
    }

    fn may_share_error_reports(&self) -> bool {
        let permission = expect_success(self.settings.error_report_share_permission());
        permission == ErrorReportSharePermission::GRANTED
    }

    fn open_package(&self, path: &Path) -> Result<Arc<dyn FileSystem>> {
        open_file_system(
            path,
            ContentAttributes::empty(),
            FileSystemProxyType::PACKAGE,
        )
    }

    fn read_content_meta(&self, path: &Path) -> Result<Vec<u8>> {
        let part = MetaPart::WithoutExtendedData;
        try_read_content_meta(&ContentPlatform, path, part).map(|(content_meta, _)| content_meta)
    }

    fn open_host_resolver(&self) -> Result<LocationResolver> {
        self.resolvers.open_location_resolver(StorageId::HOST)
    }

    fn redirect_host_program(
        &self,
        resolver: &LocationResolver,
        program_id: ProgramId,
        path: &Path,
    ) -> Result {
        resolver.erase_program_redirection(program_id)?;
        resolver.redirect_program_path(path, program_id)
    }
}

fn open_file_system(
    path: &Path,
    attributes: ContentAttributes,
    proxy_type: FileSystemProxyType,
) -> Result<Arc<dyn FileSystem>> {
    let path = ams_fssrv_sf::Path::convert(path.as_bytes())?;
    let (proxy, id) = (file_system_proxy(), ProgramId::INVALID);
    let file_system = match target_firmware() >= TargetFirmware::V16_0_0 {
        true => proxy.open_file_system_with_id(&path, attributes, id, proxy_type),
        false => proxy.open_file_system_with_id_obsolete(&path, id, proxy_type),
    };
    let file_system = file_system?.ok_or(sf::PRECONDITION_VIOLATION)?;
    Ok(Arc::new(RemoteFileSystem::from(file_system)))
}

/// Opens contents for `ams-ncm`.
struct ContentPlatform;

impl Platform for ContentPlatform {
    fn rights_id(&self, path: &Path, attributes: ContentAttributes) -> Result<RightsId> {
        let (id, key_generation) = rights_id_and_key_generation(path.as_bytes(), attributes)?;
        Ok(RightsId::new(id, key_generation))
    }

    fn program_id(&self, path: &Path, attributes: ContentAttributes) -> Result<ProgramId> {
        ams_fs_client::program_id(path.as_bytes(), attributes)
    }

    fn open_content_meta(
        &self,
        path: &Path,
        attributes: ContentAttributes,
    ) -> Result<Arc<dyn FileSystem>> {
        open_file_system(path, attributes, FileSystemProxyType::META)
    }

    fn is_development(&self) -> bool {
        unreachable!("content metas are the same on all consoles")
    }
}

/// Has the events for the observers and the contents of packages.
#[global_allocator]
static HEAP: StaticHeap<0x1_0000> = StaticHeap::new();

static OBSERVERS: ObjectPool<Subscription, { limits::OBSERVERS }> = ObjectPool::new();
static CMIF_SERVER: ServerManager<1, { limits::SESSIONS }> = ServerManager::new();
static TIPC_SERVER: TipcServer<1, { limits::SESSIONS }> = TipcServer::new();

static SERVER_THREAD: ThreadStorage<0x8000> = ThreadStorage::new();
static WATCHER_THREAD: ThreadStorage<0x4000> = ThreadStorage::new();

fn run() {
    let services = expect_success(ServiceManager::open());
    let launcher: &'static Launcher<Services> =
        Box::leak(Box::new(Launcher::new(Services::open(&services))));
    let service: &'static ShellService<Services> = Box::leak(Box::new(ShellService {
        launcher,
        observers: &OBSERVERS,
        connect: |observer| TIPC_SERVER.connect(observer),
    }));

    let name = ServiceName::new("pgl");
    let port = expect_success(services.register_service(name, limits::SHELL as u32, false));
    drop(services);
    let options = PGL_PROCESS_CONTROL_TASK.options();
    expect_success(WATCHER_THREAD.spawn(&options, || launcher.watch_processes()));
    if target_firmware() >= TargetFirmware::V12_0_0 {
        let shell = Object::<dyn tipc::IShellInterface>::from_static(service);
        TIPC_SERVER.register_object(0, port, shell);
        TIPC_SERVER.run(0);
    } else {
        let shell = Object::<dyn cmif::IShellInterface>::from_static(service);
        CMIF_SERVER.register_object(port, shell);
        CMIF_SERVER.run();
    }
}

struct ProgramLauncher;

impl SystemModule for ProgramLauncher {
    fn main() {
        thread::current().set_name(PGL_MAIN.name);
        expect_success(SERVER_THREAD.spawn(&PGL_MAIN.options(), run)).join();
    }
}

system_module!(ProgramLauncher, name = "pgl");
