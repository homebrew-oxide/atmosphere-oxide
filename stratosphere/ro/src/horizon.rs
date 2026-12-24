// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::{Deref, DerefMut};

use ams_fs_client::{RemoteFileSystem, ServiceObject, file_system_proxy, initialize_for_system};
use ams_mem::StaticHeap;
use ams_os::memory::{self, ProcessMemory, ProcessMemoryRegion};
use ams_os::thread::system::RO_MAIN;
use ams_os::thread::{self, ThreadStorage};
use ams_os::{Mutex, expect_success, target_firmware};
use ams_patcher::Target;
use ams_results::{Result, sf};
use ams_ro::{IDebugMonitorInterface, IRoInterface, ModuleId, NroHeader, NrrKind};
use ams_ro_server::{
    CertificationModuli, DebugMonitorService, RelocatableObjects, RoService, System, limits,
};
use ams_runtime::exosphere::check_api_version;
use ams_runtime::{SystemModule, system_module};
use ams_settings::{SettingsItemKey, SettingsName, SystemSettings};
use ams_sf::{AnyObject, Cmif, Object, ObjectPool, ServerManager, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};
use ams_spl::{General, Random, Spl};
use ams_svc::MemoryPermission;
use ams_svc_user::Handle;

use crate::keys;

const PORTS: usize = 3;

const MODULI: CertificationModuli = CertificationModuli {
    retail: [
        keys::RO_NRR_CERTIFICATION_MODULUS_PROD_0,
        keys::RO_NRR_CERTIFICATION_MODULUS_PROD_1,
    ],
    development: [
        keys::RO_NRR_CERTIFICATION_MODULUS_DEV_0,
        keys::RO_NRR_CERTIFICATION_MODULUS_DEV_1,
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

struct Connections {
    random: Random,
    settings: SystemSettings,
    sd_card: RemoteFileSystem<ServiceObject>,
    is_development: bool,
}

/// The services that the program uses. They are open before the first request.
struct Console(Mutex<Option<Connections>>);

impl Console {
    #[doc(alias = "InitializeSystemModule")]
    fn connect(&self, services: &ServiceManager) {
        initialize_for_system();
        let sd_card = file_system_proxy().open_sd_card_file_system();
        let sd_card = sd_card.and_then(|object| object.ok_or(sf::PRECONDITION_VIOLATION));
        let secure_monitor = expect_success(Spl::<General>::open(services));
        *self.0.lock() = Some(Connections {
            random: expect_success(Random::open(services)),
            settings: expect_success(SystemSettings::open(services)),
            sd_card: expect_success(sd_card).into(),
            is_development: secure_monitor.is_development(),
        });
    }

    fn with<R>(&self, f: impl FnOnce(&Connections) -> R) -> R {
        f(self.0.lock().as_ref().expect("the services are open"))
    }

    /// Returns a number from zero to `max` that nobody can guess.
    #[doc(alias = "GenerateSecureRandom")]
    fn random(&self, max: u64) -> u64 {
        let mut bytes = [0; 8];
        expect_success(self.with(|connections| connections.random.fill(&mut bytes)));
        u64::from_le_bytes(bytes) % (max + 1)
    }
}

impl System for Console {
    type Memory = ExclusiveMemory;

    fn map_code(&self, process: Handle, regions: &[ProcessMemoryRegion]) -> Result<u64> {
        memory::map_process_code_memory(process, regions, &mut |max| self.random(max))
    }

    fn unmap_code(&self, process: Handle, address: u64, regions: &[ProcessMemoryRegion]) -> Result {
        memory::unmap_process_code_memory(process, address, regions)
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

    #[allow(unsafe_code)]
    unsafe fn map(&self, process: Handle, address: u64, size: usize) -> Result<ExclusiveMemory> {
        ProcessMemory::map(process, address, size, &mut |max| self.random(max)).map(ExclusiveMemory)
    }

    fn is_development(&self) -> bool {
        self.with(|connections| connections.is_development)
    }

    fn is_restriction_eased(&self) -> bool {
        const NAME: SettingsName = SettingsName::new("ro");
        const KEY: SettingsItemKey = SettingsItemKey::new("ease_nro_restriction");

        let mut value = [0];
        let size = self.with(|connections| connections.settings.read_item(&NAME, &KEY, &mut value));
        size == Ok(value.len()) && value != [0]
    }

    fn apply_patches(&self, module_id: ModuleId, module: &mut [u8]) {
        let mut target = Target {
            module_id,
            module,
            offset: 0,
            protected_size: size_of::<NroHeader>(),
        };
        self.with(|connections| {
            ams_patcher::apply_patches(&connections.sd_card, "nro_patches", &mut target);
        });
    }
}

static MODULES: RelocatableObjects<Console> =
    RelocatableObjects::new(Console(Mutex::new(None)), MODULI);
static DEBUG_MONITOR: DebugMonitorService<Console> = DebugMonitorService(&MODULES);
static SESSIONS: ObjectPool<RoService<Console>, { limits::USER + limits::JIT_PLUGIN }> =
    ObjectPool::new();
static SERVER: ServerManager<PORTS, { limits::SESSIONS }> = ServerManager::new();

/// Has the lists and modules of all processes, and the buffer for a module that is compressed.
#[global_allocator]
static HEAP: StaticHeap<0x2_0000> = StaticHeap::new();

static SERVER_THREAD: ThreadStorage<0x8000> = ThreadStorage::new();

fn session(kind: NrrKind) -> Result<AnyObject<Cmif>> {
    let session: Object<dyn IRoInterface> = SESSIONS
        .insert(RoService::new(&MODULES, kind))
        .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    Ok(session.into())
}

fn run() {
    let services = expect_success(ServiceManager::open());
    MODULES.system().connect(&services);
    check_api_version();

    let port = |name, sessions: usize| {
        let name = ServiceName::new(name);
        expect_success(services.register_service(name, sessions as u32, false))
    };
    let debug_monitor = Object::<dyn IDebugMonitorInterface>::from_static(&DEBUG_MONITOR);
    SERVER.register_object(port("ro:dmnt", limits::DEBUG_MONITOR), debug_monitor);
    SERVER.register_factory(port("ldr:ro", limits::USER), || session(NrrKind::USER));
    if target_firmware() >= TargetFirmware::V7_0_0 {
        let port = port("ro:1", limits::JIT_PLUGIN);
        SERVER.register_factory(port, || session(NrrKind::JIT_PLUGIN));
    }
    SERVER.run();
}

struct ModuleLoader;

impl SystemModule for ModuleLoader {
    fn main() {
        thread::current().set_name(RO_MAIN.name);
        expect_success(SERVER_THREAD.spawn(&RO_MAIN.options(), run)).join();
    }
}

system_module!(ModuleLoader, name = "ro");
