// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The languages, settings and version of the system that programs see.
//!
//! [`MODULE`] stands in front of two services:
//!
//! - In `set`, a game gets the language and the region that the user chose for it.
//! - In `set:sys`, the [settings on the SD card](ams_mitm_core::settings) replace those of the
//!   system, and the home menu shows the version of Atmosphere. The list of Bluetooth devices can be
//!   on the SD card, so that all systems on it share the controllers.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod bluetooth;
mod firmware;
mod language;
mod system;

pub use language::{ISetMitmInterface, SetMitmInterfaceClient};
pub use system::{ISetSysMitmInterface, SetSysMitmInterfaceClient};

use ams_mitm_core::{Module, install_mitm, wait_initialized};
use ams_os::expect_success;
use ams_os::thread::ThreadStorage;
use ams_os::thread::system::{self as threads, SystemThread};
use ams_sf::{ForwardSession, ObjectPool, ServerManager};

const MAX_SESSIONS: usize = 60;
const POINTER_BUFFER_SIZE: usize = 0x200;

static FORWARDS: ObjectPool<ForwardSession, MAX_SESSIONS> = ObjectPool::new();
static THREAD: ThreadStorage<0x8000> = ThreadStorage::new();

/// The servers in front of `set` and `set:sys`.
pub static MODULE: Module = Module::new(
    &THREAD,
    SystemThread {
        name: "ams.mitm_set.IpcServer",
        priority: threads::SETTINGS_IPC_SERVER.priority - 1,
    },
    main,
);

fn main() {
    static SERVER: ServerManager<2, MAX_SESSIONS, POINTER_BUFFER_SIZE> = ServerManager::new();
    wait_initialized();
    let port = expect_success(install_mitm(language::NAME, language::should_mitm));
    SERVER.register_mitm(port, language::accept);
    let port = expect_success(install_mitm(system::NAME, |_| true));
    SERVER.register_mitm(port, system::accept);
    SERVER.run();
}
