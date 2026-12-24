// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Redirects host names with a hosts file on the SD card.
//!
//! [`MODULE`] stands in front of `sfdnsres`, where programs ask for the addresses of hosts. The file
//! is the first of these in `/atmosphere/hosts` that exists:
//!
//! - `emummc_0001.txt` with the ID of the emuMMC, then `emummc.txt`, if there is an emuMMC
//! - `sysmmc.txt` without an emuMMC
//! - `default.txt`, which the module creates
//!
//! `/atmosphere/logs/dns_mitm_startup.log` tells which file it was and what is in it. See
//! [`Redirections`] for the format.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod debug;
mod hosts;
mod messages;
#[cfg(test)]
mod random;
mod redirection;
mod resolver;

pub use hosts::Redirections;
pub use resolver::{IResolver, ResolverClient};

use ams_mitm_core::{Module, install_mitm, settings, wait_initialized};
use ams_os::expect_success;
use ams_os::thread::ThreadStorage;
use ams_os::thread::system::{self, SystemThread};
use ams_sf::ServerManager;

const MAX_SESSIONS: usize = 30;
/// Besides the thread of the module.
const EXTRA_THREADS: usize = 7;
const STACK_SIZE: usize = 0x8000;

const SERVER_THREAD: SystemThread = SystemThread {
    name: "ams.mitm_dns.IpcServer",
    priority: system::SOCKET_RESOLVER_IPC_SERVER.priority - 1,
};

static THREAD: ThreadStorage<STACK_SIZE> = ThreadStorage::new();

/// The server in front of `sfdnsres`. It does nothing if the user switched it off.
pub static MODULE: Module = Module::new(&THREAD, SERVER_THREAD, main);

fn main() {
    static SERVER: ServerManager<1, MAX_SESSIONS> = ServerManager::new();
    static THREADS: [ThreadStorage<STACK_SIZE>; EXTRA_THREADS] =
        [const { ThreadStorage::new() }; EXTRA_THREADS];
    wait_initialized();
    if !settings::is_enabled("enable_dns_mitm") {
        return;
    }
    if settings::is_enabled("enable_dns_mitm_debug_log") {
        debug::start_log();
    }
    redirection::load();

    let port = expect_success(install_mitm(resolver::NAME, |_| true));
    SERVER.register_mitm(port, resolver::accept);
    // A request can wait for the network, and the others go on meanwhile.
    let run = |storage: &'static ThreadStorage<STACK_SIZE>| {
        expect_success(storage.spawn(&SERVER_THREAD.options(), || SERVER.run()))
    };
    let threads = THREADS.each_ref().map(run);
    SERVER.run();
    threads.into_iter().for_each(|thread| thread.join());
}
