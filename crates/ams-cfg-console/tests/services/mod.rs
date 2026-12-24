// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service manager. It is a static, so a program can only have one test with it.

use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_sm::{Manager, ServiceManager};
use ams_svc_user::simulation::PROCESS_ID;

pub fn spawn(main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage: &ThreadStorage<0x4000> = Box::leak(Box::new(ThreadStorage::new()));
    let options = ThreadOptions::new("test", 16);
    storage.spawn(&options, main).unwrap()
}

pub fn start_service_manager() -> &'static ServiceManager {
    ams_sm_server::initialize(PROCESS_ID..=PROCESS_ID);
    for worker in 0..ams_sm_server::WORKERS {
        // The service manager never ends, and nor do its threads.
        drop(spawn(move || ams_sm_server::run(worker)));
    }
    let services = Box::leak(Box::new(ServiceManager::open().unwrap()));
    // Until then nobody gets a session of `fsp-srv`.
    let manager = Manager::open(services).unwrap();
    manager.end_initial_defers().unwrap();
    services
}
