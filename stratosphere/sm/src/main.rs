// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
mod horizon {
    use core::array;

    use ams_mem::StaticHeap;
    use ams_os::expect_success;
    use ams_os::thread::system::{SM_DISPATCHER_THREAD, SM_MAIN};
    use ams_os::thread::{self, JoinHandle, ThreadStorage};
    use ams_runtime::{SystemModule, system_module};
    use ams_sm_server::WORKERS;
    use ams_svc_user::{Handle, InitialProcessIdRangeInfo, SystemInfoType, system_info};

    /// Nothing allocates, but programs need a heap.
    #[global_allocator]
    static HEAP: StaticHeap<0x10> = StaticHeap::new();

    /// The stack of the main thread, which `sm.json` sets, is too small for the server.
    static DISPATCHERS: [ThreadStorage<0x4000>; WORKERS] =
        [const { ThreadStorage::new() }; WORKERS];

    fn initial_process_id(end: InitialProcessIdRangeInfo) -> u64 {
        let kind = SystemInfoType::INITIAL_PROCESS_ID_RANGE;
        expect_success(system_info(kind, Handle::INVALID, end.0))
    }

    struct ServiceManager;

    impl SystemModule for ServiceManager {
        fn main() {
            thread::current().set_name(SM_MAIN.name);
            let first = initial_process_id(InitialProcessIdRangeInfo::MINIMUM);
            let last = initial_process_id(InitialProcessIdRangeInfo::MAXIMUM);
            ams_sm_server::initialize(first..=last);

            let options = SM_DISPATCHER_THREAD.options();
            let threads: [JoinHandle; WORKERS] = array::from_fn(|worker| {
                let run = move || ams_sm_server::run(worker);
                expect_success(DISPATCHERS[worker].spawn(&options, run))
            });
            threads.into_iter().for_each(JoinHandle::join);
        }
    }

    system_module!(ServiceManager, name = "sm");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
