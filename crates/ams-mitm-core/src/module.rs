// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;
use core::fmt;

use ams_os::expect_success;
use ams_os::thread::system::SystemThread;
use ams_os::thread::{JoinHandle, ThreadStorage};
use ams_results::Result;

trait Storage: Sync {
    fn create(&'static self, thread: SystemThread, main: fn()) -> Result<JoinHandle>;
}

impl<const STACK_SIZE: usize> Storage for ThreadStorage<STACK_SIZE> {
    fn create(&'static self, thread: SystemThread, main: fn()) -> Result<JoinHandle> {
        self.create(&thread.options(), main)
    }
}

/// A part of the program with a thread of its own.
///
/// ```
/// use ams_mitm_core::{Module, wait_initialized};
/// use ams_os::thread::{ThreadStorage, system};
///
/// static THREAD: ThreadStorage<0x4000> = ThreadStorage::new();
/// pub static MODULE: Module = Module::new(&THREAD, system::MITM_SYSUPDATER_IPC_SERVER, serve);
///
/// fn serve() {
///     wait_initialized();
///     // Register and run the servers.
/// }
/// ```
#[doc(alias("ModuleTraits", "ModuleDefinition", "DEFINE_MITM_MODULE_CLASS"))]
pub struct Module {
    storage: &'static dyn Storage,
    thread: SystemThread,
    main: fn(),
}

impl Module {
    pub const fn new<const STACK_SIZE: usize>(
        storage: &'static ThreadStorage<STACK_SIZE>,
        thread: SystemThread,
        main: fn(),
    ) -> Self {
        Self {
            storage,
            thread,
            main,
        }
    }
}

impl fmt::Debug for Module {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Module").field(&self.thread).finish()
    }
}

/// Starts the threads of all modules and waits until they end.
#[doc(alias("LaunchAllModules", "WaitAllModules"))]
pub fn run_modules(modules: &[&'static Module]) {
    let create = |module: &&'static Module| {
        expect_success(module.storage.create(module.thread, module.main))
    };
    let threads: Vec<_> = modules.iter().map(create).collect();
    threads.iter().for_each(JoinHandle::start);
    threads.into_iter().for_each(JoinHandle::join);
}
