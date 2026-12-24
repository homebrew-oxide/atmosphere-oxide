// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client with a running server.

use ams_memlet::{IMemletService, Memlet};
use ams_memlet_server::Service;
use ams_os::SharedMemory;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::os;
use ams_sf::{Object, ServerManager, Session};
use ams_svc::MemoryPermission;
use ams_svc_user::simulation;

const MIB: usize = 1 << 20;

static SERVER: ServerManager<1, 1> = ServerManager::new();
static SERVICE: Service = Service;
static SERVER_THREAD: ThreadStorage<0x4000> = ThreadStorage::new();

#[test]
fn clients_get_memory_that_they_can_map() {
    simulation::run(|| {
        let options = ThreadOptions::new("server", 16);
        let server = SERVER_THREAD.spawn(&options, || SERVER.run()).unwrap();
        let object = Object::<dyn IMemletService>::from_static(&SERVICE);
        let session = Session::new(SERVER.connect(object).unwrap()).unwrap();
        let memlet = Memlet::from_session(session);

        let sizes = [2 * MIB, MIB];
        let mut memories = sizes.map(|size| {
            let memory: SharedMemory = memlet.create_applet_shared_memory(size).unwrap();
            assert_eq!(memory.size(), size);
            memory
        });
        // The kernel checks the size and the permission when it maps the memory.
        let mapped = memories.each_mut().map(|memory| {
            let memory = memory.map(MemoryPermission::READ_WRITE).unwrap();
            memory.cast::<u8>().addr()
        });
        assert_ne!(mapped[0], mapped[1]);

        for (size, error) in [
            (MIB + 1, os::INVALID_PARAMETER),
            (129 * MIB, os::INVALID_PARAMETER),
            (0, os::OUT_OF_MEMORY),
        ] {
            let result = memlet.create_applet_shared_memory(size);
            assert_eq!(result.unwrap_err(), error);
        }

        drop(memlet);
        SERVER.request_stop();
        server.join();
    });
}
