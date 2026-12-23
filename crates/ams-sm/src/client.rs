// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Result, svc};
use ams_sf::{SendProcessId, TipcSession};
use ams_svc_user::{OwnedHandle, connect_to_named_port, sleep_thread};

use crate::interface::{ManagerInterfaceClient, UserInterfaceClient};
use crate::types::{MitmProcessInfo, OverrideStatus, ServiceName};

/// The time between two attempts to reach the service manager in nanoseconds.
const RETRY_INTERVAL: i64 = 50_000_000;

/// A session of the service manager.
///
/// Requests wait for each other, and some take until another program is ready. So a thread that
/// must not wait for others opens its own session.
#[derive(Debug)]
pub struct ServiceManager {
    client: UserInterfaceClient<TipcSession>,
}

impl ServiceManager {
    /// Connects to the service manager. Waits for it if it did not start yet.
    #[doc(alias = "Initialize")]
    #[doc(alias = "smAtmosphereOpenSession")]
    pub fn open() -> Result<Self> {
        let session = loop {
            match connect_to_named_port(c"sm:") {
                Err(svc::NOT_FOUND) => sleep_thread(RETRY_INTERVAL),
                session => break session?,
            }
        };
        let client = UserInterfaceClient::from(TipcSession::new(session));
        client.register_client(SendProcessId)?;
        Ok(Self { client })
    }

    /// Returns a new session of a service. Waits until the service exists.
    #[doc(alias = "GetServiceHandle")]
    pub fn get_service(&self, name: ServiceName) -> Result<OwnedHandle> {
        self.client.get_service(name)?.ok_or(svc::INVALID_HANDLE)
    }

    /// Makes this program the service `name` and returns the port for its clients.
    pub fn register_service(
        &self,
        name: ServiceName,
        max_sessions: u32,
        is_light: bool,
    ) -> Result<OwnedHandle> {
        self.client
            .register_service(name, max_sessions, is_light)?
            .ok_or(svc::INVALID_HANDLE)
    }

    pub fn unregister_service(&self, name: ServiceName) -> Result {
        self.client.unregister_service(name)
    }

    pub fn has_service(&self, name: ServiceName) -> Result<bool> {
        self.client.has_service(name)
    }

    /// Waits until a service exists.
    pub fn wait_service(&self, name: ServiceName) -> Result {
        self.client.wait_service(name)
    }

    /// Puts this program between the service `name` and its clients.
    ///
    /// Returns the port for the clients, and the session on which the service manager asks whether
    /// a client should go through this program.
    pub fn install_mitm(&self, name: ServiceName) -> Result<(OwnedHandle, OwnedHandle)> {
        let (port, query) = self.client.install_mitm(name)?;
        port.zip(query).ok_or(svc::INVALID_HANDLE)
    }

    pub fn uninstall_mitm(&self, name: ServiceName) -> Result {
        self.client.uninstall_mitm(name)
    }

    /// Lets clients of `name` wait until this program calls [`Self::install_mitm`] and
    /// [`Self::clear_future_mitm`].
    pub fn declare_future_mitm(&self, name: ServiceName) -> Result {
        self.client.declare_future_mitm(name)
    }

    pub fn clear_future_mitm(&self, name: ServiceName) -> Result {
        self.client.clear_future_mitm(name)
    }

    /// Returns the client of the session that this program accepted last from the port of
    /// [`Self::install_mitm`], and a session of the real service.
    #[doc(alias = "AcknowledgeSession")]
    pub fn acknowledge_mitm_session(
        &self,
        name: ServiceName,
    ) -> Result<(MitmProcessInfo, OwnedHandle)> {
        let (info, session) = self.client.acknowledge_mitm_session(name)?;
        Ok((info, session.ok_or(svc::INVALID_HANDLE)?))
    }

    pub fn has_mitm(&self, name: ServiceName) -> Result<bool> {
        self.client.has_mitm(name)
    }

    /// Waits until a program is between the service `name` and its clients.
    pub fn wait_mitm(&self, name: ServiceName) -> Result {
        self.client.wait_mitm(name)
    }
}

impl Drop for ServiceManager {
    #[doc(alias = "smAtmosphereCloseSession")]
    fn drop(&mut self) {
        // If a session just closes, the service manager unregisters all services of the program.
        // This request only fails if the service manager is gone.
        let _ = self.client.detach_client(SendProcessId);
    }
}

/// A session of the part of the service manager that is for the process manager.
#[derive(Debug)]
pub struct Manager {
    client: ManagerInterfaceClient<TipcSession>,
}

impl Manager {
    #[doc(alias = "smManagerInitialize")]
    pub fn open(services: &ServiceManager) -> Result<Self> {
        let session = services.get_service(ServiceName::new("sm:m"))?;
        Ok(Self {
            client: TipcSession::new(session).into(),
        })
    }

    /// Tells which services a process can use, according to its access control data.
    pub fn register_process(
        &self,
        process_id: u64,
        program_id: u64,
        status: OverrideStatus,
        acid: &[u8],
        aci: &[u8],
    ) -> Result {
        self.client
            .register_process_with_override(process_id, program_id, status, acid, aci)
    }

    pub fn unregister_process(&self, process_id: u64) -> Result {
        self.client.unregister_process(process_id)
    }

    /// Lets requests for services go on that wait for the end of the startup.
    pub fn end_initial_defers(&self) -> Result {
        self.client.end_initial_defers()
    }

    pub fn has_mitm(&self, name: ServiceName) -> Result<bool> {
        self.client.has_mitm(name)
    }
}
