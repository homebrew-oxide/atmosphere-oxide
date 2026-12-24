// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service that the process manager asks before it starts a program.

use ams_mitm::pm::{IPmInterface, SERVICE_NAME};
use ams_mitm_core::Module;
use ams_ncm_types::ProgramId;
use ams_os::expect_success;
use ams_os::thread::ThreadStorage;
use ams_os::thread::system::{self, SystemThread};
use ams_sf::{Object, Result, ServerManager};
use ams_sm::{OverrideStatus, ServiceManager};

const MAX_SESSIONS: usize = 1;

#[doc(alias = "PmService")]
struct Service;

impl IPmInterface for Service {
    fn prepare_launch_program(
        &self,
        program_id: u64,
        status: OverrideStatus,
        is_application: bool,
    ) -> Result<u64> {
        let program_id = ProgramId(program_id);
        Ok(ams_fs_mitm::prepare_launch(
            program_id,
            status,
            is_application,
        ))
    }
}

/// The thread looks for files on the SD card, which takes more than 16 KiB.
static THREAD: ThreadStorage<0x8000> = ThreadStorage::new();

pub static MODULE: Module = Module::new(
    &THREAD,
    SystemThread {
        name: "ams.mitm_pm.IpcServer",
        priority: system::FS_WORKER_THREAD_POOL.priority - 2,
    },
    main,
);

fn main() {
    static SERVER: ServerManager<1, MAX_SESSIONS> = ServerManager::new();
    let services = expect_success(ServiceManager::open());
    let port = services.register_service(SERVICE_NAME, MAX_SESSIONS as u32, false);
    let object = Object::<dyn IPmInterface>::from_static(&Service);
    SERVER.register_object(expect_success(port), object);
    SERVER.run();
}

#[cfg(test)]
mod tests {
    use ams_mitm::pm::PmInterfaceClient;
    use ams_mitm_core::run_modules;
    use ams_sf::Session;
    use ams_sm_mock::{MockServices, spawn};
    use ams_svc_user::simulation;

    use super::*;

    #[test]
    fn programs_need_no_more_memory() {
        static MANAGER: MockServices = MockServices::new();
        simulation::run(|| {
            MANAGER.start();
            core::mem::forget(spawn(|| run_modules(&[&MODULE])));
            let services = ServiceManager::open().unwrap();
            let session = services.get_service(SERVICE_NAME).unwrap();
            let client = PmInterfaceClient::from(Session::new(session).unwrap());
            for is_application in [false, true] {
                let status = OverrideStatus::default();
                let size =
                    client.prepare_launch_program(0x0100_0000_0000_1000, status, is_application);
                assert_eq!(size, Ok(0));
            }
        });
    }
}
