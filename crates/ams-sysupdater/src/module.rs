// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use core::fmt;

use ams_fssrv::StorageOnNcaCreator;
use ams_mitm_core::{Module, wait_initialized};
use ams_ncm::RemoteContentManager;
use ams_nim::NetworkInstallManager;
use ams_os::thread::{ThreadStorage, system};
use ams_os::{Mutex, expect_success};
use ams_results::Result;
use ams_settings::SystemSettings;
use ams_sf::{Object, ObjectPool, ServerManager};
use ams_sm::{ServiceManager, ServiceName};
use ams_spl::{Fs, Spl};
use ams_updater::BCT_PUBLIC_KEY_SIZE;

use crate::console::Services;
use crate::{ISystemUpdateInterface, SystemUpdateService};

#[doc(alias = "SystemUpdateServiceName")]
const NAME: ServiceName = ServiceName::new("ams:su");
/// How many clients can use the service at the same time.
#[doc(alias = "SystemUpdateMaxSessions")]
const PORT_SESSIONS: u32 = 1;
const MAX_SESSIONS: usize = PORT_SESSIONS as usize + 3;
const POINTER_BUFFER_SIZE: usize = 1 << 10;

/// What the crate needs from the program.
#[derive(Clone)]
pub struct Configuration {
    /// Opens archives with the keys of the console.
    pub creator: StorageOnNcaCreator,
    pub spl: &'static Spl<Fs>,
    /// The key in the boot configurations of a boot loader that replaces the one of Nintendo.
    #[doc(alias = "CustomPublicKey")]
    pub custom_public_key: [u8; BCT_PUBLIC_KEY_SIZE],
    /// Whether the boot ROM of the console has no bug that lets others start their programs.
    pub is_rcm_bug_patched: bool,
}

impl fmt::Debug for Configuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Configuration")
            .field("is_rcm_bug_patched", &self.is_rcm_bug_patched)
            .finish_non_exhaustive()
    }
}

static CONFIGURATION: Mutex<Option<Configuration>> = Mutex::new(None);

/// Sets the configuration, which has to happen before [`MODULE`] runs.
pub fn set_up(configuration: Configuration) {
    *CONFIGURATION.lock() = Some(configuration);
}

/// Prepares the service. This needs a lot of the stack, which the server gets back afterwards.
#[inline(never)]
fn open_service(
    services: &ServiceManager,
    configuration: Configuration,
) -> Result<SystemUpdateService> {
    let console = Services {
        content_manager: Arc::new(RemoteContentManager::new(services)?),
        network_install_manager: NetworkInstallManager::new(services)?,
        settings: SystemSettings::open(services)?,
        spl: configuration.spl,
        custom_public_key: configuration.custom_public_key,
        is_rcm_bug_patched: configuration.is_rcm_bug_patched,
    };
    let creator = configuration.creator;
    Ok(SystemUpdateService::new(Arc::new(console), creator))
}

/// Upstream has half of this. Reading a content meta takes more than 32 KiB here.
static THREAD: ThreadStorage<0x1_0000> = ThreadStorage::new();

/// The server of `ams:su`. The program needs [`set_up`] before this runs.
#[doc(alias = "MitmModule")]
pub static MODULE: Module = Module::new(&THREAD, system::MITM_SYSUPDATER_IPC_SERVER, main);

fn main() {
    static SERVER: ServerManager<1, MAX_SESSIONS, POINTER_BUFFER_SIZE> = ServerManager::new();
    static SERVICE: ObjectPool<SystemUpdateService, 1> = ObjectPool::new();

    wait_initialized();
    let configuration = CONFIGURATION.lock().take();
    let configuration = configuration.expect("there is no configuration");
    let services = expect_success(ServiceManager::open());
    let service = expect_success(open_service(&services, configuration));
    let object: Option<Object<dyn ISystemUpdateInterface>> = SERVICE.insert(service);
    let port = expect_success(services.register_service(NAME, PORT_SESSIONS, false));
    SERVER.register_object(port, object.expect("the module only runs once"));
    SERVER.run();
}
