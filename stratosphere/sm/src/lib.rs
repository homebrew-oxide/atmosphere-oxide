// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service manager.
//!
//! Programs register services here and connect to those of others. A program can also put itself
//! between a service and its clients. Requests for something that is not there yet wait for it.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod access_control;
mod cmif;
mod registry;

use core::ops::RangeInclusive;

use ams_os::{Mutex, expect_success};
use ams_results::{Result, sf, tipc};
use ams_sf::{
    AnyObject, ClientProcessId, InBuffer, Object, ObjectPool, OutMoveHandle, Tipc, TipcServer,
};
use ams_sm::{IManagerInterface, IUserInterface, MitmProcessInfo, OverrideStatus, ServiceName};
use ams_svc_user::ipc::MessageBuffer;
use ams_svc_user::{Handle, OwnedHandle, manage_named_port, process_id};

use registry::Registry;

/// The number of threads that have to call [`run`].
pub const WORKERS: usize = 2;

#[doc(alias = "MaxSessionsManager")]
const MANAGER_SESSIONS: u32 = 1;
#[doc(alias = "MaxSessionsUser")]
const USER_SESSIONS: usize = 0x50 + 8 - MANAGER_SESSIONS as usize;

/// Every thread can still hold one session that is closed for the kernel already.
const SESSIONS_PER_WORKER: usize = (MANAGER_SESSIONS as usize + USER_SESSIONS) / WORKERS + 1;

static SERVER: TipcServer<WORKERS, SESSIONS_PER_WORKER, { cmif::MAX_DEFERRED_WORDS }> =
    TipcServer::with_fallback(answer_unknown);
static USERS: ObjectPool<User, { USER_SESSIONS + WORKERS }> = ObjectPool::new();
static REGISTRY: Mutex<Registry> = Mutex::new(Registry::new());

/// A client of the port `sm:`.
struct User {
    /// The process that said who it is.
    client: Mutex<Option<u64>>,
}

impl User {
    fn client(&self) -> Result<u64> {
        self.client.lock().ok_or(ams_results::sm::INVALID_CLIENT)
    }
}

impl Drop for User {
    fn drop(&mut self) {
        if let Ok(client) = self.client() {
            REGISTRY.lock().disconnect(client);
        }
    }
}

impl IUserInterface for User {
    fn register_client(&self, client: ClientProcessId) -> Result {
        *self.client.lock() = Some(client.0);
        Ok(())
    }

    fn get_service(&self, name: ServiceName) -> Result<OutMoveHandle> {
        let session = REGISTRY.lock().connect(self.client()?, name)?;
        Ok(session.into())
    }

    fn register_service(
        &self,
        name: ServiceName,
        max_sessions: u32,
        is_light: bool,
    ) -> Result<OutMoveHandle> {
        let client = self.client()?;
        let port = REGISTRY
            .lock()
            .register_service(client, name, max_sessions, is_light)?;
        SERVER.resume_deferred();
        Ok(port.into())
    }

    fn unregister_service(&self, name: ServiceName) -> Result {
        REGISTRY.lock().unregister_service(self.client()?, name)
    }

    fn detach_client(&self, _client: ClientProcessId) -> Result {
        *self.client.lock() = None;
        Ok(())
    }

    fn install_mitm(&self, name: ServiceName) -> Result<(OutMoveHandle, OutMoveHandle)> {
        let (port, query) = REGISTRY.lock().install_mitm(self.client()?, name)?;
        SERVER.resume_deferred();
        Ok((port.into(), query.into()))
    }

    fn uninstall_mitm(&self, name: ServiceName) -> Result {
        REGISTRY.lock().uninstall_mitm(self.client()?, name)
    }

    fn acknowledge_mitm_session(
        &self,
        name: ServiceName,
    ) -> Result<(MitmProcessInfo, OutMoveHandle)> {
        let (client, session) = REGISTRY.lock().acknowledge(self.client()?, name)?;
        SERVER.resume_deferred();
        Ok((client, session.into()))
    }

    fn has_mitm(&self, name: ServiceName) -> Result<bool> {
        self.client()?;
        REGISTRY.lock().has_mitm(name)
    }

    fn wait_mitm(&self, name: ServiceName) -> Result {
        self.client()?;
        REGISTRY.lock().wait_mitm(name)
    }

    fn declare_future_mitm(&self, name: ServiceName) -> Result {
        REGISTRY.lock().declare_future_mitm(self.client()?, name)
    }

    fn clear_future_mitm(&self, name: ServiceName) -> Result {
        REGISTRY.lock().clear_future_mitm(self.client()?, name)?;
        SERVER.resume_deferred();
        Ok(())
    }

    fn has_service(&self, name: ServiceName) -> Result<bool> {
        self.client()?;
        REGISTRY.lock().has_service(name)
    }

    fn wait_service(&self, name: ServiceName) -> Result {
        self.client()?;
        REGISTRY.lock().wait_service(name)
    }
}

/// The process manager, which is the client of `sm:m`.
struct Manager;

impl IManagerInterface for Manager {
    fn register_process(&self, process_id: u64, acid: InBuffer<'_>, aci: InBuffer<'_>) -> Result {
        self.register_process_with_override(process_id, 0, OverrideStatus::default(), acid, aci)
    }

    fn unregister_process(&self, process_id: u64) -> Result {
        REGISTRY.lock().unregister_process(process_id)
    }

    fn end_initial_defers(&self) {
        let is_first = REGISTRY.lock().end_initial_defers();
        // The secure monitor can know more about the version of the system by now.
        #[cfg(target_os = "horizon")]
        match is_first {
            true => ams_runtime::update_approximate_target_firmware(),
            false => ams_runtime::update_target_firmware(),
        }
        #[cfg(not(target_os = "horizon"))]
        let _ = is_first;
        SERVER.resume_deferred();
    }

    fn has_mitm(&self, name: ServiceName) -> Result<bool> {
        REGISTRY.lock().has_mitm(name)
    }

    fn register_process_with_override(
        &self,
        process_id: u64,
        program_id: u64,
        override_status: OverrideStatus,
        acid: InBuffer<'_>,
        aci: InBuffer<'_>,
    ) -> Result {
        REGISTRY
            .lock()
            .register_process(process_id, program_id, override_status, acid, aci)
    }
}

fn accept_user() -> Result<AnyObject<Tipc>> {
    let user = User {
        client: Mutex::new(None),
    };
    let user: Object<dyn IUserInterface> =
        USERS.insert(user).ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    Ok(user.into())
}

fn answer_unknown(
    object: &AnyObject<Tipc>,
    message: MessageBuffer<'_>,
) -> Result<Option<OwnedHandle>> {
    let user = object.downcast_ref::<dyn IUserInterface>();
    cmif::answer(&**user.ok_or(tipc::INVALID_METHOD)?, message)
}

/// Creates the ports. Afterwards clients can already connect.
///
/// `initial_processes` are the IDs of the programs that the kernel started.
#[doc(alias = "InitializeTipcServer")]
pub fn initialize(initial_processes: RangeInclusive<u64>) {
    let user_port = expect_success(manage_named_port(c"sm:", USER_SESSIONS as i32));
    let manager_port = {
        let mut registry = REGISTRY.lock();
        registry.set_initial_processes(initial_processes);
        let this_process = expect_success(process_id(Handle::CURRENT_PROCESS));
        let name = ServiceName::new("sm:m");
        expect_success(registry.register_service(this_process, name, MANAGER_SESSIONS, false))
    };
    SERVER.register_object(
        0,
        manager_port,
        Object::<dyn IManagerInterface>::from_static(&Manager),
    );
    SERVER.register_factory(1, user_port.expect("the port has no handle"), accept_user);
}

/// Serves the clients. Every thread needs its own number below [`WORKERS`].
#[doc(alias = "LoopProcessTipcServer")]
pub fn run(worker: usize) {
    SERVER.run(worker);
}
