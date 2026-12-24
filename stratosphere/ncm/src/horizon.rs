// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;

use ams_lr::interface::ILocationResolverManager;
use ams_lr::{LocationResolverManagerService, ResolverPools};
use ams_mem::StaticMemory;
use ams_ncm::interface::IContentManager;
use ams_ncm::{
    ContentManager, ContentManagerConfig, ContentManagerService, ContentMetaHeap, ContentMetaHeaps,
    LocalContentManager, RemotePlatform, ServicePools,
};
use ams_os::expect_success;
use ams_os::thread::system::{
    NCM_CONTENT_MANAGER_SERVER_IPC_SESSION, NCM_LOCATION_RESOLVER_SERVER_IPC_SESSION,
    NCM_MAIN_WAIT_THREADS,
};
use ams_os::thread::{self, ThreadStorage};
use ams_runtime::{SystemModule, system_module};
use ams_sf::{Object, ServerManager};
use ams_sm::{ServiceManager, ServiceName};
use ams_spl::{General, Spl};
use ams_svc_user::OwnedHandle;

use crate::heap;

/// How many clients a service can have.
const CLIENTS: usize = 16;

/// Each client can also have storages, databases or resolvers open.
const SESSIONS: usize = CLIENTS + 16;

type Server = ServerManager<1, SESSIONS, 0x400>;

static CONTENT_MANAGER_SERVER: Server = Server::new();
static LOCATION_RESOLVER_SERVER: Server = Server::new();
static CONTENT_MANAGER_THREAD: ThreadStorage<0x1_0000> = ThreadStorage::new();
static LOCATION_RESOLVER_THREAD: ThreadStorage<0x8000> = ThreadStorage::new();
static SERVICE_POOLS: ServicePools<SESSIONS> = ServicePools::new();
static RESOLVER_POOLS: ResolverPools = ResolverPools::new();

/// Makes a heap for databases.
macro_rules! content_meta_heap {
    ($size:literal) => {{
        static MEMORY: StaticMemory<$size> = StaticMemory::new();
        static HEAP: ContentMetaHeap = ContentMetaHeap::new();
        HEAP.initialize(MEMORY.take());
        &HEAP
    }};
}

fn create_content_manager() -> Arc<dyn ContentManager> {
    let services = expect_success(ServiceManager::open());
    let is_development = expect_success(Spl::<General>::open(&services)).is_development();
    drop(services);
    let heaps = ContentMetaHeaps {
        system: content_meta_heap!(0x8_0000),
        game_card: content_meta_heap!(0x8_0000),
        sd_and_user: content_meta_heap!(0x28_0000),
        heap_state: heap::state,
    };
    let manager = LocalContentManager::new(
        Arc::new(RemotePlatform::new(is_development)),
        heaps,
        &ContentManagerConfig::default(),
    );
    Arc::new(expect_success(manager))
}

fn register_service(name: &str) -> OwnedHandle {
    let services = expect_success(ServiceManager::open());
    let name = ServiceName::new(name);
    expect_success(services.register_service(name, CLIENTS as u32, false))
}

struct ContentManagerModule;

impl SystemModule for ContentManagerModule {
    fn main() {
        thread::current().set_name(NCM_MAIN_WAIT_THREADS.name);
        ams_fs_client::initialize_with_multi_session_for_system();
        ams_fs_client::set_enabled_auto_abort(false);

        // The stack of this thread, which `ncm.json` sets, is too small for this.
        let options = NCM_CONTENT_MANAGER_SERVER_IPC_SESSION.options();
        let content_manager_server = CONTENT_MANAGER_THREAD.spawn(&options, || {
            let manager = create_content_manager();
            let resolvers = LocationResolverManagerService::new(manager.clone(), &RESOLVER_POOLS);
            let resolvers: Object<dyn ILocationResolverManager> =
                Object::from_static(Box::leak(Box::new(resolvers)));
            let options = NCM_LOCATION_RESOLVER_SERVER_IPC_SESSION.options();
            let location_resolver_server = LOCATION_RESOLVER_THREAD.spawn(&options, || {
                LOCATION_RESOLVER_SERVER.register_object(register_service("lr"), resolvers);
                LOCATION_RESOLVER_SERVER.run();
            });
            expect_success(location_resolver_server);

            let service = ContentManagerService::new(manager, &SERVICE_POOLS);
            let service: Object<dyn IContentManager> =
                Object::from_static(Box::leak(Box::new(service)));
            CONTENT_MANAGER_SERVER.register_object(register_service("ncm"), service);
            CONTENT_MANAGER_SERVER.run();
        });
        expect_success(content_manager_server).join();
    }
}

system_module!(ContentManagerModule, name = "ncm");
