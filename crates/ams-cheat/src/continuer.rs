// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Lets the application continue after events.
//!
//! Since 6.0.0, the kernel can lock up if a new thread of the application continues from another
//! core than its own. So each core has a thread for this.

use ams_os::thread::system::DMNT_MULTI_CORE_EVENT_MANAGER;
use ams_os::thread::{IdealCore, ThreadStorage};
use ams_os::{MessageQueue, expect_success, target_firmware};
use ams_results::{Result, svc};
use ams_sf::TargetFirmware;
use ams_svc_user::{
    ContinueFlag, DebugInfo, DebugThreadParam, Handle, continue_debug_event, debug_event,
    debug_thread_param, legacy_continue_debug_event,
};

const CORE_COUNT: usize = 4;
/// The core of the system. It continues everything but new threads.
const SYSTEM_CORE: usize = CORE_COUNT - 1;

#[derive(Debug)]
struct Worker {
    processes: MessageQueue<Handle, 1>,
    results: MessageQueue<Result, 1>,
    thread: ThreadStorage<0x2000>,
}

#[derive(Debug)]
#[doc(alias = "DebugEventsManager")]
pub struct Continuer {
    workers: [Worker; CORE_COUNT],
}

impl Continuer {
    pub const fn new() -> Self {
        Self {
            workers: [const {
                Worker {
                    processes: MessageQueue::new(),
                    results: MessageQueue::new(),
                    thread: ThreadStorage::new(),
                }
            }; CORE_COUNT],
        }
    }

    /// Starts the threads.
    pub fn start(&'static self) {
        for (core, worker) in self.workers.iter().enumerate() {
            let options = DMNT_MULTI_CORE_EVENT_MANAGER
                .options()
                .on_core(IdealCore::Core(core as u8));
            let thread = expect_success(worker.thread.create(&options, || worker.serve()));
            thread.set_core_mask(IdealCore::Core(core as u8), 1 << core);
            thread.start();
        }
    }

    /// Takes all events of a process and lets it continue. Only one thread may do this at a time.
    #[doc(alias = "ContinueCheatProcess")]
    pub fn continue_process(&self, debug: Handle) -> Result {
        let mut core = SYSTEM_CORE;
        while let Ok(event) = debug_event(debug) {
            if let Some(DebugInfo::CreateThread { thread_id, .. }) = event.info() {
                core = match debug_thread_param(debug, thread_id, DebugThreadParam::CURRENT_CORE) {
                    Err(error) if error == svc::PROCESS_TERMINATED => return Err(error),
                    result => expect_success(result).1 as usize,
                };
            }
        }
        let worker = &self.workers[core];
        worker.processes.send(debug);
        worker.results.receive()
    }
}

impl Worker {
    #[doc(alias = "PerCoreThreadFunction")]
    fn serve(&self) {
        loop {
            let debug = self.processes.receive();
            let flags = ContinueFlag::EXCEPTION_HANDLED | ContinueFlag::CONTINUE_ALL;
            self.results
                .send(if target_firmware() >= TargetFirmware::V3_0_0 {
                    continue_debug_event(debug, flags, &[])
                } else {
                    legacy_continue_debug_event(debug, flags.bits(), 0)
                });
        }
    }
}
