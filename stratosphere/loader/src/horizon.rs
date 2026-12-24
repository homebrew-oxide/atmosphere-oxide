// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

extern crate alloc;

use alloc::borrow::Cow;
use alloc::boxed::Box;
use core::ops::{Deref, DerefMut};

use ams_cfg::{Overrides, SdCard};
use ams_cfg_console::{RemoteConsole, RemoteSdCard};
use ams_fs::{CodeVerificationData, FileSystem, try_box};
use ams_fs_atmosphere::{
    ProgramCode, open_code_for_atmosphere, open_code_for_atmosphere_with_redirection,
};
use ams_fs_client::{initialize_for_system, open_code_file_system, set_enabled_auto_abort};
use ams_ldr::{IDebugMonitorInterface, IProcessManagerInterface, IShellInterface, NsoHeader};
use ams_loader_server::{AcidModuli, Loader, System, limits};
use ams_lr::{LocationResolverManager, Path};
use ams_mem::StaticHeap;
use ams_ncm_types::{ProgramId, StorageId};
use ams_os::memory::{self, ProcessMemory};
use ams_os::thread::system::LDR_MAIN;
use ams_os::thread::{self, ThreadStorage};
use ams_os::{Mutex, expect_success};
use ams_patcher::Target;
use ams_results::{Result, fs};
use ams_ro::ModuleId;
use ams_runtime::exosphere::check_api_version;
use ams_runtime::{SystemModule, system_module};
use ams_sf::{Object, ServerManager};
use ams_sm::{OverrideStatus, ServiceManager, ServiceName};
use ams_spl::{General, Random, Spl};
use ams_svc::{CreateProcessParameter, MemoryPermission};
use ams_svc_user::{Handle, OwnedHandle};

use crate::keys;

const PORTS: usize = 3;

const MODULI: AcidModuli = AcidModuli {
    retail: [
        keys::FS_ACID_SIGN_MODULUS_PROD_0,
        keys::FS_ACID_SIGN_MODULUS_PROD_1,
    ],
    development: [
        keys::FS_ACID_SIGN_MODULUS_DEV_0,
        keys::FS_ACID_SIGN_MODULUS_DEV_1,
    ],
};

/// Memory of another process that only this program uses.
struct ExclusiveMemory(ProcessMemory);

#[allow(unsafe_code)]
impl Deref for ExclusiveMemory {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // SAFETY: `System::map` makes sure that nothing else uses the memory.
        unsafe { &*self.0.as_ptr() }
    }
}

#[allow(unsafe_code)]
impl DerefMut for ExclusiveMemory {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: As above.
        unsafe { self.0.as_mut_slice() }
    }
}

type Services = &'static ServiceManager;

struct Connections {
    sd_card: SdCard<RemoteSdCard<Services>>,
    overrides: Overrides,
    console: RemoteConsole<Services, fn(ProgramId) -> bool>,
    resolvers: LocationResolverManager,
    random: Random,
    is_development: bool,
    is_usb_30_force_enabled: bool,
}

/// The services that the program uses. They are open before the first request.
struct Console(Mutex<Option<Connections>>);

impl Console {
    #[doc(alias = "InitializeSystemModule")]
    fn connect(&self, services: Services) {
        initialize_for_system();
        set_enabled_auto_abort(false);
        let resolvers = expect_success(LocationResolverManager::new(services));
        let secure_monitor = expect_success(Spl::<General>::open(services));
        *self.0.lock() = Some(Connections {
            sd_card: SdCard::new(RemoteSdCard::new(services)),
            overrides: Overrides::new(),
            console: RemoteConsole::new(services, |program_id| LOADER.has_launched(program_id)),
            resolvers,
            random: expect_success(Random::open(services)),
            is_development: secure_monitor.is_development(),
            is_usb_30_force_enabled: secure_monitor.is_usb30_force_enabled(),
        });
    }

    fn with<R>(&self, f: impl FnOnce(&Connections) -> R) -> R {
        f(self.0.lock().as_ref().expect("the services are open"))
    }
}

impl System for Console {
    type Memory = ExclusiveMemory;

    fn create_process(
        &self,
        parameter: &CreateProcessParameter,
        capabilities: &[u32],
    ) -> Result<OwnedHandle> {
        ams_svc_user::create_process(parameter, capabilities)
    }

    #[allow(unsafe_code)]
    unsafe fn map(&self, process: Handle, address: u64, size: usize) -> Result<ExclusiveMemory> {
        ProcessMemory::map(process, address, size, &mut |max| self.random(max)).map(ExclusiveMemory)
    }

    fn set_permission(
        &self,
        process: Handle,
        address: u64,
        size: u64,
        permission: MemoryPermission,
    ) -> Result {
        memory::set_process_memory_permission(process, address, size, permission)
    }

    fn random(&self, max: u64) -> u64 {
        let mut bytes = [0; 8];
        expect_success(self.with(|connections| connections.random.fill(&mut bytes)));
        u64::from_le_bytes(bytes) % (max + 1)
    }

    fn is_development(&self) -> bool {
        self.with(|connections| connections.is_development)
    }

    fn is_usb_30_force_enabled(&self) -> bool {
        self.with(|connections| connections.is_usb_30_force_enabled)
    }

    fn apply_patches(&self, module_id: ModuleId, module: &mut [u8]) {
        let sd_card = self.with(|connections| connections.sd_card.file_system());
        let Some(sd_card) = sd_card else {
            return;
        };
        // Patches are for the file, whose header is not part of the module.
        let mut target = Target {
            module_id,
            module,
            offset: size_of::<NsoHeader>(),
            protected_size: size_of::<NsoHeader>(),
        };
        ams_patcher::apply_patches(&*sd_card, "exefs_patches", &mut target);
    }

    fn capture_override_status(&self, program_id: ProgramId) -> OverrideStatus {
        self.with(|connections| {
            let Connections {
                sd_card,
                overrides,
                console,
                ..
            } = connections;
            overrides.capture(sd_card, console, program_id)
        })
    }

    fn hbl_path(&self) -> Cow<'static, [u8]> {
        self.with(|connections| connections.overrides.hbl_path())
    }

    fn is_sd_card_initialized(&self) -> bool {
        self.with(|connections| connections.sd_card.is_initialized())
    }

    fn open_redirected_code(
        &self,
        program: &ProgramCode<'_>,
        hbl_path: Option<&[u8]>,
        is_specific: bool,
    ) -> Result<Box<dyn FileSystem>> {
        let code = open_code_for_atmosphere_with_redirection(program, hbl_path, is_specific);
        Ok(code?.0)
    }

    fn open_code(&self, program: &ProgramCode<'_>) -> Result<Box<dyn FileSystem>> {
        Ok(open_code_for_atmosphere(program)?.0)
    }

    fn open_installed_code(
        &self,
        program: &ProgramCode<'_>,
    ) -> Result<(Box<dyn FileSystem>, CodeVerificationData)> {
        let ProgramCode {
            path,
            attributes,
            program_id,
            storage_id,
            ..
        } = *program;
        let (code, data) = open_code_file_system(path, attributes, program_id, storage_id)?;
        Ok((try_box(code, fs::ALLOCATION_MEMORY_FAILED_IN_CODE_A)?, data))
    }

    fn registered_program_path(&self, program_id: ProgramId) -> Result<Path> {
        self.with(|connections| {
            let resolver = connections.resolvers.open_registered_location_resolver()?;
            resolver.resolve_program_path(program_id)
        })
    }

    fn program_path(&self, storage_id: StorageId, program_id: ProgramId) -> Result<Path> {
        self.with(|connections| {
            let resolver = connections.resolvers.open_location_resolver(storage_id)?;
            resolver.resolve_program_path(program_id)
        })
    }

    fn redirect_program_path(
        &self,
        storage_id: StorageId,
        program_id: ProgramId,
        path: &Path,
    ) -> Result {
        self.with(|connections| {
            let resolver = connections.resolvers.open_location_resolver(storage_id)?;
            resolver.redirect_program_path(path, program_id)
        })
    }

    fn html_document_path(&self, storage_id: StorageId, program_id: ProgramId) -> Result<Path> {
        self.with(|connections| {
            let resolver = connections.resolvers.open_location_resolver(storage_id)?;
            resolver.resolve_application_html_document_path(program_id)
        })
    }

    fn redirect_html_document_path(
        &self,
        storage_id: StorageId,
        program_id: ProgramId,
        path: &Path,
    ) -> Result {
        self.with(|connections| {
            let resolver = connections.resolvers.open_location_resolver(storage_id)?;
            resolver.redirect_application_html_document_path(path, program_id, program_id)
        })
    }
}

static LOADER: Loader<Console> = Loader::new(Console(Mutex::new(None)), MODULI);
static SERVER: ServerManager<PORTS, { limits::SESSIONS }, { limits::POINTER_BUFFER_SIZE }> =
    ServerManager::new();

/// Has the descriptions of the last programs, open files, and what the user configured.
#[global_allocator]
static HEAP: StaticHeap<0x4_0000> = StaticHeap::new();

static SERVER_THREAD: ThreadStorage<0x8000> = ThreadStorage::new();

fn run() {
    let services = Box::leak(Box::new(expect_success(ServiceManager::open())));
    LOADER.system().connect(services);
    check_api_version();

    let port = |name, sessions: usize| {
        let name = ServiceName::new(name);
        expect_success(services.register_service(name, sessions as u32, false))
    };
    let process_manager = Object::<dyn IProcessManagerInterface>::from_static(&LOADER);
    SERVER.register_object(port("ldr:pm", limits::PROCESS_MANAGER), process_manager);
    let shell = Object::<dyn IShellInterface>::from_static(&LOADER);
    SERVER.register_object(port("ldr:shel", limits::SHELL), shell);
    let debug_monitor = Object::<dyn IDebugMonitorInterface>::from_static(&LOADER);
    SERVER.register_object(port("ldr:dmnt", limits::DEBUG_MONITOR), debug_monitor);
    SERVER.run();
}

struct ProgramLoader;

impl SystemModule for ProgramLoader {
    fn main() {
        thread::current().set_name(LDR_MAIN.name);
        expect_success(SERVER_THREAD.spawn(&LDR_MAIN.options(), run)).join();
    }
}

system_module!(ProgramLoader, name = "loader");
