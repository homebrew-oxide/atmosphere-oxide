// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Servers between a service and its clients.
//!
//! The interface of such a server only has the commands that it changes. All others go to the real
//! service, and also the ones that return [`SHOULD_FORWARD_TO_SESSION`].
//!
//! ```no_run
//! use ams_results::sf;
//! use ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION;
//! use ams_sf::*;
//! use ams_sm::{MitmProcessInfo, ServiceName};
//!
//! const NAME: ServiceName = ServiceName::new("example");
//! const SESSIONS: usize = 4;
//!
//! mitm_interface! {
//!     trait IExample(0x1234_5678) => ExampleClient {
//!         [3] fn value(&self, key: u32) -> Result<u32>;
//!     }
//! }
//!
//! struct Example {
//!     service: Object<ForwardSession>,
//!     client: MitmProcessInfo,
//! }
//!
//! impl IExample for Example {
//!     fn value(&self, key: u32) -> Result<u32> {
//!         if !self.client.override_status.is_hbl() {
//!             return Err(SHOULD_FORWARD_TO_SESSION);
//!         }
//!         let value = ExampleClient::from(self.service.clone()).value(key)?;
//!         Ok(value + 1)
//!     }
//! }
//!
//! static SERVER: ServerManager<1, SESSIONS, 0x100> = ServerManager::new();
//! static SERVICES: ObjectPool<ForwardSession, SESSIONS> = ObjectPool::new();
//! static EXAMPLES: ObjectPool<Example, SESSIONS> = ObjectPool::new();
//!
//! fn accept() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)> {
//!     let (client, service) = ams_mitm::acknowledge(NAME, &SERVICES)?;
//!     let example: Object<dyn IExample> = EXAMPLES
//!         .insert(Example { service: service.clone(), client })
//!         .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
//!     Ok((example.into(), service))
//! }
//!
//! # fn main() -> Result {
//! let port = ams_mitm::install_mitm(NAME, |client| client.program_id == 0x0100_0000_0000_1000)?;
//! SERVER.register_mitm(port, accept);
//! SERVER.run();
//! # Ok(())
//! # }
//! ```
//!
//! [`SHOULD_FORWARD_TO_SESSION`]: ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION

#![no_std]
#![forbid(unsafe_code)]

pub mod pm;

use ams_os::thread::{ThreadStorage, system};
use ams_os::{Mutex, expect_success};
use ams_results::sf;
use ams_sf::{ForwardSession, Object, ObjectPool, Result, ServerManager, Session, interface};
use ams_sm::{MitmProcessInfo, ServiceManager, ServiceName};
use ams_svc_user::OwnedHandle;

interface! {
    /// What the service manager asks a server between a service and its clients.
    pub trait IMitmQueryService(0xEC6B_E3FF) => MitmQueryServiceClient {
        /// Whether the session of a client goes through this program.
        [65000] fn should_mitm(&self, client: MitmProcessInfo) -> Result<bool>;
    }
}

/// Decides whether the session of a client goes through this program.
///
/// It must not use the service manager, which waits for it.
#[doc(alias = "MitmQueryFunction")]
pub type Query = fn(&MitmProcessInfo) -> bool;

struct QueryService(Query);

impl IMitmQueryService for QueryService {
    fn should_mitm(&self, client: MitmProcessInfo) -> Result<bool> {
        Ok(self.0(&client))
    }
}

/// How many services a program can stand in front of.
pub const MAX_SERVICES: usize = 8;

static QUERIES: ServerManager<0, MAX_SERVICES> = ServerManager::new();
static QUERY_SERVICES: ObjectPool<QueryService, MAX_SERVICES> = ObjectPool::new();

/// Starts the thread that answers the service manager, which does nothing else until it has the
/// answer.
#[doc(alias = "QueryServerProcessThreadMain")]
fn start_query_thread() {
    static THREAD: ThreadStorage<0x4000> = ThreadStorage::new();
    static IS_RUNNING: Mutex<bool> = Mutex::new(false);
    let mut is_running = IS_RUNNING.lock();
    if !*is_running {
        let options = system::MITM_SF_QUERY_SERVER_PROCESS_THREAD.options();
        // It runs as long as the program, so nobody waits for it.
        core::mem::forget(expect_success(THREAD.spawn(&options, || QUERIES.run())));
        *is_running = true;
    }
}

/// Puts this program between the service `name` and its clients.
///
/// Returns the port for [`ServerManager::register_mitm`]. The first call starts a thread, on which
/// `query` runs for every new client.
///
/// # Errors
///
/// [`OUT_OF_SESSION_MEMORY`](sf::hipc::OUT_OF_SESSION_MEMORY) after [`MAX_SERVICES`] services, and
/// the errors of [`ServiceManager::install_mitm`].
#[doc(alias(
    "InstallMitmServerImpl",
    "RegisterMitmServer",
    "RegisterMitmQueryHandle"
))]
pub fn install_mitm(name: ServiceName, query: Query) -> Result<OwnedHandle> {
    start_query_thread();
    let query: Object<dyn IMitmQueryService> = QUERY_SERVICES
        .insert(QueryService(query))
        .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    let services = ServiceManager::open()?;
    let (port, session) = services.install_mitm(name)?;
    QUERIES.add_session(session, query)?;
    // Clients can come now that somebody answers.
    services.clear_future_mitm(name)?;
    Ok(port)
}

/// Returns the client that just connected to the port of [`install_mitm`], and its session of the
/// real service.
///
/// The service manager lets the next client wait until the server calls this.
#[doc(alias = "AcknowledgeMitmSession")]
pub fn acknowledge<const N: usize>(
    name: ServiceName,
    sessions: &'static ObjectPool<ForwardSession, N>,
) -> Result<(MitmProcessInfo, Object<ForwardSession>)> {
    // Requests of other threads can wait for this one, so they must not share a session.
    let (client, session) = ServiceManager::open()?.acknowledge_mitm_session(name)?;
    let session = ForwardSession::new(sessions, Session::new(session)?, client.process_id)
        .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    Ok((client, session))
}
