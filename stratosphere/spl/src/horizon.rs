// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_mem::StaticHeap;
use ams_os::thread::system::SPL_MAIN;
use ams_os::thread::{self, ThreadStorage};
use ams_os::{expect_success, target_firmware};
use ams_results::sf;
use ams_runtime::{SystemModule, system_module};
use ams_sf::{Object, ObjectPool, ServerManager};
use ams_sm::{ServiceManager, ServiceName};
use ams_spl::smc::Console;
use ams_spl::{
    ICryptoInterface, IDeprecatedGeneralInterface, IEsInterface, IFsInterface, IGeneralInterface,
    IManuInterface, IRandomInterface, ISslInterface, KeySource,
};
use ams_spl_server::{KeySources, SecureMonitorManager, Service, limits};

use crate::keys;

const PORTS: usize = 7;

const KEY_SOURCES: Option<KeySources> = match (
    keys::SPL_KEY_GENERATION_SOURCE,
    keys::SPL_AES_KEY_DECRYPTION_SOURCE,
) {
    (Some(key_generation), Some(aes_key_decryption)) => Some(KeySources {
        key_generation: KeySource(key_generation),
        aes_key_decryption: KeySource(aes_key_decryption),
    }),
    _ => None,
};

static MANAGER: SecureMonitorManager<Console> = SecureMonitorManager::new(
    Console,
    match KEY_SOURCES {
        Some(sources) => sources,
        // The program ends before it uses these.
        None => KeySources {
            key_generation: KeySource([0; 16]),
            aes_key_decryption: KeySource([0; 16]),
        },
    },
);

/// Serves the interfaces that have no key slots.
static SHARED_SERVICE: Service<Console> = Service::new(&MANAGER);
static SERVICES: ObjectPool<Service<Console>, { limits::OBJECTS }> = ObjectPool::new();
static SERVER: ServerManager<PORTS, { limits::SESSIONS }, { limits::POINTER_BUFFER }> =
    ServerManager::new();

/// Nothing allocates, but programs need a heap.
#[global_allocator]
static HEAP: StaticHeap<0x10> = StaticHeap::new();

/// The stack of the main thread, which `spl.json` sets, is too small for the server.
static SERVER_THREAD: ThreadStorage<0x4000> = ThreadStorage::new();

/// Gives each client an object with an interface.
macro_rules! factory {
    ($interface:ident) => {
        || {
            let service: Object<dyn $interface> = SERVICES
                .insert(Service::new(&MANAGER))
                .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
            Ok(service.into())
        }
    };
}

fn register_services() {
    let services = expect_success(ServiceManager::open());
    let try_port = |name, sessions: usize| {
        services.register_service(ServiceName::new(name), sessions as u32, false)
    };
    let port = |name, sessions| expect_success(try_port(name, sessions));

    let firmware = target_firmware();
    if firmware >= TargetFirmware::V4_0_0 {
        let general = Object::<dyn IGeneralInterface>::from_static(&SHARED_SERVICE);
        SERVER.register_object(port("spl:", limits::GENERAL), general);
    } else {
        let deprecated = factory!(IDeprecatedGeneralInterface);
        SERVER.register_factory(port("spl:", limits::DEPRECATED), deprecated);
    }
    let random = Object::<dyn IRandomInterface>::from_static(&SHARED_SERVICE);
    SERVER.register_object(port("csrng", limits::RANDOM), random);
    if firmware >= TargetFirmware::V4_0_0 {
        SERVER.register_factory(port("spl:mig", limits::CRYPTO), factory!(ICryptoInterface));
        SERVER.register_factory(port("spl:fs", limits::FS), factory!(IFsInterface));
        SERVER.register_factory(port("spl:ssl", limits::SSL), factory!(ISslInterface));
        SERVER.register_factory(port("spl:es", limits::ES), factory!(IEsInterface));
    }
    // The program also works without this one.
    if firmware >= TargetFirmware::V5_0_0
        && let Ok(port) = try_port("spl:manu", limits::MANU)
    {
        SERVER.register_factory(port, factory!(IManuInterface));
    }
}

struct SecurePlatformServices;

impl SystemModule for SecurePlatformServices {
    fn main() {
        thread::current().set_name(SPL_MAIN.name);
        assert!(KEY_SOURCES.is_some(), "built without the key sources");
        let server = SERVER_THREAD.spawn(&SPL_MAIN.options(), || {
            MANAGER.initialize();
            register_services();
            SERVER.run();
        });
        expect_success(server).join();
    }
}

system_module!(SecurePlatformServices, name = "spl");
