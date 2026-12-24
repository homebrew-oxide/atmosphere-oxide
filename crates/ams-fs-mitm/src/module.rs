// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_mitm_core::{Module, install_mitm};
use ams_os::expect_success;
use ams_os::thread::system::{self, SystemThread};
use ams_os::thread::{JoinHandle, ThreadStorage};
use ams_results::{Result, sf};
use ams_sf::{AnyObject, Cmif, ForwardSession, Object, ObjectPool, ServerManager};
use ams_sm::ServiceName;

use crate::service::{FsMitm, IFsMitmInterface};

const NAME: ServiceName = ServiceName::new("fsp-srv");

const MAX_SESSIONS: usize = 61;
/// Images can use the session of a client that is gone, until the next client opens them.
const MAX_FORWARD_SESSIONS: usize = MAX_SESSIONS + 0x20;
const POINTER_BUFFER_SIZE: usize = 0x800;
const MAX_DOMAINS: usize = 0x40;
const MAX_DOMAIN_OBJECTS: usize = 0x4000;

const STACK_SIZE: usize = 0x8000;
/// How many threads answer requests next to the one of the module.
#[doc(alias = "NumExtraThreads")]
const EXTRA_THREADS: usize = 4;

static FORWARDS: ObjectPool<ForwardSession, MAX_FORWARD_SESSIONS> = ObjectPool::new();
static SERVICES: ObjectPool<FsMitm, MAX_SESSIONS> = ObjectPool::new();

#[doc(alias = "OnNeedsToAccept")]
fn accept() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)> {
    let (client, service) = ams_mitm::acknowledge(NAME, &FORWARDS)?;
    let object = FsMitm {
        client,
        service: service.clone(),
    };
    let object: Object<dyn IFsMitmInterface> = SERVICES
        .insert(object)
        .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    Ok((object.into(), service))
}

const THREAD: SystemThread = SystemThread {
    name: "ams.mitm.fs.IpcServer",
    priority: system::FS_WORKER_THREAD_POOL.priority - 1,
};

/// The server in front of `fsp-srv`. The program needs [`set_up`](crate::set_up) before this runs.
pub static MODULE: Module = Module::new(&STACK, THREAD, main);

static STACK: ThreadStorage<STACK_SIZE> = ThreadStorage::new();

#[doc(alias = "ProcessForServerOnAllThreads")]
fn main() {
    static SERVER: ServerManager<
        1,
        MAX_SESSIONS,
        POINTER_BUFFER_SIZE,
        MAX_DOMAINS,
        MAX_DOMAIN_OBJECTS,
    > = ServerManager::new();
    static STACKS: [ThreadStorage<STACK_SIZE>; EXTRA_THREADS] =
        [const { ThreadStorage::new() }; EXTRA_THREADS];

    let port = expect_success(install_mitm(NAME, FsMitm::should_mitm));
    SERVER.register_mitm(port, accept);
    let threads = STACKS.each_ref().map(|stack| {
        let thread = stack.spawn(&THREAD.options(), || SERVER.run());
        expect_success(thread)
    });
    SERVER.run();
    threads.into_iter().for_each(JoinHandle::join);
}
