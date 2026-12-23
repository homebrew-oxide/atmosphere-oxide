// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The programs and services that the service manager knows.

use core::ops::RangeInclusive;

use ams_mitm::MitmQueryServiceClient;
use ams_ncm_types::{AtmosphereProgramId, SystemProgramId};
use ams_os::expect_success;
use ams_results::{Result, sm, svc, tipc};
use ams_sf::client::NewObject;
use ams_sf::{Connection, ObjectId, Session};
use ams_sm::{MitmProcessInfo, OverrideStatus, ServiceName};
use ams_svc_user::{Handle, OwnedHandle, connect_to_port, create_port, create_session};

use crate::access_control::{self, Access, Source};

#[doc(alias = "ProcessCountMax")]
const MAX_PROCESSES: usize = 0x50;
#[doc(alias = "ServiceCountMax")]
const MAX_SERVICES: usize = 0x180;
#[doc(alias = "MitmCountMax")]
const MAX_MITMS: usize = 0x20;
#[doc(alias = "AccessControlSizeMax")]
const MAX_ACCESS_CONTROL_SIZE: usize = 0x200;

/// Services that programs only get after [`Registry::end_initial_defers`], because they do not work
/// earlier.
#[doc(alias = "InitiallyDeferredServices")]
const INITIALLY_DEFERRED: [ServiceName; 1] = [ServiceName::new("fsp-srv")];

/// Programs that start the system. It could wait for itself with another program in the middle.
#[doc(alias = "IsMitmDisallowed")]
const WITHOUT_MITM: [u64; 7] = [
    SystemProgramId::LOADER.0,
    SystemProgramId::PM.0,
    SystemProgramId::SPL.0,
    SystemProgramId::BOOT.0,
    SystemProgramId::NCM.0,
    AtmosphereProgramId::MITM.0,
    SystemProgramId::CREPORT.0,
];

/// The session to ask a program in the middle.
///
/// Unlike [`Session`], it does not send a request when it closes. The other program could be the one
/// that waits for the service manager, and then nobody would answer.
#[derive(Debug)]
struct QuerySession(OwnedHandle);

impl Connection for QuerySession {
    type Object = Session;

    fn session(&self) -> Handle {
        self.0.raw()
    }

    fn object_id(&self) -> Option<ObjectId> {
        None
    }

    fn pointer_buffer_size(&self) -> u16 {
        0
    }

    fn object(&self, _object: NewObject) -> Option<Session> {
        None
    }
}

struct Process {
    id: u64,
    program_id: u64,
    override_status: OverrideStatus,
    access_control: [u8; MAX_ACCESS_CONTROL_SIZE],
    access_control_size: usize,
}

struct Service {
    name: ServiceName,
    owner: u64,
    port: OwnedHandle,
    max_sessions: i32,
    is_light: bool,
}

/// A program between a service and its clients.
struct Mitm {
    service: ServiceName,
    owner: u64,
    port: OwnedHandle,
    query: QuerySession,
    /// The client that the program has to accept next, and a session of the real service.
    waiting: Option<(MitmProcessInfo, OwnedHandle)>,
}

/// The state of the service manager.
///
/// A result of [`tipc::REQUEST_DEFERRED`] means that the client has to wait. Methods that can end
/// this say so.
pub struct Registry {
    /// The programs that the kernel started. They may do everything.
    initial_processes: RangeInclusive<u64>,
    processes: [Option<Process>; MAX_PROCESSES],
    services: [Option<Service>; MAX_SERVICES],
    mitms: [Option<Mitm>; MAX_MITMS],
    /// Services whose clients wait until a program is ready to be in the middle.
    future_mitms: [Option<ServiceName>; MAX_MITMS],
    has_ended_initial_defers: bool,
}

#[doc(alias = "ValidateServiceName")]
fn check_name(name: ServiceName) -> Result {
    let size = name.0.iter().position(|&byte| byte == 0);
    let (text, rest) = name.0.split_at(size.unwrap_or(ServiceName::MAX_LEN));
    if text.is_empty() || rest.iter().any(|&byte| byte != 0) {
        return Err(sm::INVALID_SERVICE_NAME);
    }
    Ok(())
}

impl Registry {
    /// Makes a registry without any initial processes.
    pub const fn new() -> Self {
        Self {
            initial_processes: RangeInclusive::new(1, 0),
            processes: [const { None }; MAX_PROCESSES],
            services: [const { None }; MAX_SERVICES],
            mitms: [const { None }; MAX_MITMS],
            future_mitms: [None; MAX_MITMS],
            has_ended_initial_defers: false,
        }
    }

    /// Sets the IDs of the programs that the kernel started.
    #[doc(alias = "InitialProcessIdLimits")]
    pub fn set_initial_processes(&mut self, ids: RangeInclusive<u64>) {
        assert!(!ids.is_empty());
        self.initial_processes = ids;
    }

    fn process(&self, id: u64) -> Option<&Process> {
        self.processes
            .iter()
            .flatten()
            .find(|process| process.id == id)
    }

    fn service(&self, name: ServiceName) -> Option<&Service> {
        self.services
            .iter()
            .flatten()
            .find(|service| service.name == name)
    }

    fn mitm(&self, service: ServiceName) -> Option<&Mitm> {
        self.mitms
            .iter()
            .flatten()
            .find(|mitm| mitm.service == service)
    }

    fn mitm_mut(&mut self, service: ServiceName) -> Option<&mut Mitm> {
        self.mitms
            .iter_mut()
            .flatten()
            .find(|mitm| mitm.service == service)
    }

    fn check_client(&self, client: u64) -> Result {
        match self.initial_processes.contains(&client) || self.process(client).is_some() {
            true => Ok(()),
            false => Err(sm::INVALID_CLIENT),
        }
    }

    fn check_access(&self, client: u64, name: ServiceName, access: Access) -> Result {
        if self.initial_processes.contains(&client) {
            return Ok(());
        }
        let process = self.process(client).ok_or(sm::INVALID_CLIENT)?;
        let list = &process.access_control[..process.access_control_size];
        access_control::check_service(list, name, access)
    }

    /// Adds a program with the services that it wants, which must all be in the restriction.
    pub fn register_process(
        &mut self,
        id: u64,
        program_id: u64,
        override_status: OverrideStatus,
        restriction: impl Source,
        wanted: impl Source,
    ) -> Result {
        let access_control_size = wanted.size();
        if access_control_size > MAX_ACCESS_CONTROL_SIZE {
            return Err(sm::TOO_LARGE_ACCESS_CONTROL);
        }
        let mut free = self.processes.iter_mut().filter(|entry| entry.is_none());
        let free = free.next().ok_or(sm::OUT_OF_PROCESSES)?;
        if access_control_size == 0 {
            return Err(sm::NOT_ALLOWED);
        }
        let mut access_control = [0; MAX_ACCESS_CONTROL_SIZE];
        wanted.read(0, &mut access_control[..access_control_size]);
        access_control::check_list(restriction, &access_control[..access_control_size])?;
        *free = Some(Process {
            id,
            program_id,
            override_status,
            access_control,
            access_control_size,
        });
        Ok(())
    }

    pub fn unregister_process(&mut self, id: u64) -> Result {
        let is_wanted = |entry: &Option<Process>| entry.as_ref().is_some_and(|it| it.id == id);
        let mut entries = self.processes.iter_mut();
        *entries
            .find(|entry| is_wanted(entry))
            .ok_or(sm::INVALID_CLIENT)? = None;
        Ok(())
    }

    pub fn has_service(&self, name: ServiceName) -> Result<bool> {
        check_name(name)?;
        Ok(self.service(name).is_some())
    }

    pub fn wait_service(&self, name: ServiceName) -> Result {
        match self.has_service(name)? {
            true => Ok(()),
            false => Err(tipc::REQUEST_DEFERRED),
        }
    }

    /// Connects a client with a service or with the program in the middle.
    ///
    /// The program in the middle decides whether it wants the client.
    #[doc(alias = "GetServiceHandle")]
    pub fn connect(&mut self, client: u64, name: ServiceName) -> Result<OwnedHandle> {
        check_name(name)?;
        self.check_access(client, name, Access::Client)?;

        let is_waiting = self.service(name).is_none()
            || !self.has_ended_initial_defers && INITIALLY_DEFERRED.contains(&name)
            || self.has_future_mitm(name)
            || self.mitm(name).is_some_and(|mitm| mitm.waiting.is_some());
        if is_waiting {
            return Err(tipc::REQUEST_DEFERRED);
        }
        self.connect_now(client, name).map_err(|error| match error {
            svc::OUT_OF_SESSIONS => sm::OUT_OF_SESSIONS,
            error => error,
        })
    }

    #[doc(alias = "GetServiceHandleImpl")]
    #[doc(alias = "GetMitmServiceHandleImpl")]
    fn connect_now(&mut self, client: u64, name: ServiceName) -> Result<OwnedHandle> {
        let port = self.service(name).ok_or(sm::NOT_REGISTERED)?.port.raw();
        let Some(mitm) = self.mitm(name).filter(|mitm| mitm.owner != client) else {
            return connect_to_port(port);
        };
        let client = self.process_info(client);
        let query = MitmQueryServiceClient::from(&mitm.query);
        if WITHOUT_MITM.contains(&client.program_id) || !expect_success(query.should_mitm(client)) {
            return connect_to_port(port);
        }
        let forward = connect_to_port(port)?;
        // Both ports have the same limit, and the service has a session for each one of this port.
        let session = expect_success(connect_to_port(mitm.port.raw()));
        if let Some(mitm) = self.mitm_mut(name) {
            mitm.waiting = Some((client, forward));
        }
        Ok(session)
    }

    #[doc(alias = "GetMitmProcessInfo")]
    fn process_info(&self, id: u64) -> MitmProcessInfo {
        let process = self.process(id).expect("the client has no process");
        MitmProcessInfo {
            process_id: id,
            program_id: process.program_id,
            override_status: process.override_status,
        }
    }

    /// Creates the port of a new service. Clients may wait for it.
    pub fn register_service(
        &mut self,
        client: u64,
        name: ServiceName,
        max_sessions: u32,
        is_light: bool,
    ) -> Result<OwnedHandle> {
        check_name(name)?;
        self.check_access(client, name, Access::Host)?;
        if self.service(name).is_some() {
            return Err(sm::ALREADY_REGISTERED);
        }
        let mut free = self.services.iter_mut().filter(|entry| entry.is_none());
        let free = free.next().ok_or(sm::OUT_OF_SERVICES)?;
        let max_sessions = max_sessions as i32;
        let (server, port) = create_port(max_sessions, is_light, None)?;
        *free = Some(Service {
            name,
            owner: client,
            port,
            max_sessions,
            is_light,
        });
        Ok(server)
    }

    pub fn unregister_service(&mut self, client: u64, name: ServiceName) -> Result {
        check_name(name)?;
        self.check_client(client)?;
        let service = self.service(name).ok_or(sm::NOT_REGISTERED)?;
        if service.owner != client {
            return Err(sm::NOT_ALLOWED);
        }
        self.remove_services(|service| service.name == name);
        Ok(())
    }

    /// Removes the services of a client that is gone.
    #[doc(alias = "OnClientDisconnected")]
    pub fn disconnect(&mut self, client: u64) {
        self.remove_services(|service| service.owner == client);
    }

    #[doc(alias = "UnregisterServiceImpl")]
    fn remove_services(&mut self, is_removed: impl Fn(&Service) -> bool) {
        for entry in &mut self.services {
            if let Some(service) = entry.take_if(|service| is_removed(service)) {
                remove_mitm(&mut self.mitms, service.name);
            }
        }
    }

    pub fn has_mitm(&self, name: ServiceName) -> Result<bool> {
        check_name(name)?;
        Ok(self.mitm(name).is_some())
    }

    pub fn wait_mitm(&self, name: ServiceName) -> Result {
        match self.has_mitm(name)? {
            true => Ok(()),
            false => Err(tipc::REQUEST_DEFERRED),
        }
    }

    /// Puts a program between a service and its clients.
    ///
    /// Returns the port for the clients and the session with the questions whether the program wants
    /// one. Clients have to wait until [`Self::clear_future_mitm`]. Others may wait for this in
    /// [`Self::wait_mitm`].
    pub fn install_mitm(
        &mut self,
        client: u64,
        name: ServiceName,
    ) -> Result<(OwnedHandle, OwnedHandle)> {
        check_name(name)?;
        self.check_access(client, name, Access::Host)?;
        let service = self.service(name).ok_or(tipc::REQUEST_DEFERRED)?;
        let (max_sessions, is_light) = (service.max_sessions, service.is_light);
        if self.mitm(name).is_some() {
            return Err(sm::ALREADY_REGISTERED);
        }
        let free = self.mitms.iter().position(Option::is_none);
        let free = free.ok_or(sm::OUT_OF_SERVICES)?;
        let is_declared = self.has_future_mitm(name);
        if !is_declared && !self.future_mitms.contains(&None) {
            return Err(sm::OUT_OF_SERVICES);
        }

        let (server, port) = create_port(max_sessions, is_light, None)?;
        let (query_server, query) = create_session(false, 0)?;
        self.mitms[free] = Some(Mitm {
            service: name,
            owner: client,
            port,
            query: QuerySession(query),
            waiting: None,
        });
        if !is_declared {
            self.add_future_mitm(name)?;
        }
        Ok((server, query_server))
    }

    pub fn uninstall_mitm(&mut self, client: u64, name: ServiceName) -> Result {
        check_name(name)?;
        self.check_client(client)?;
        self.service(name).ok_or(sm::NOT_REGISTERED)?;
        let mitm = self.mitm(name).ok_or(sm::NOT_REGISTERED)?;
        if mitm.owner != client {
            return Err(sm::NOT_ALLOWED);
        }
        remove_mitm(&mut self.mitms, name);
        Ok(())
    }

    #[doc(alias = "HasFutureMitmDeclaration")]
    fn has_future_mitm(&self, name: ServiceName) -> bool {
        self.future_mitms.contains(&Some(name))
    }

    #[doc(alias = "AddFutureMitmDeclaration")]
    fn add_future_mitm(&mut self, name: ServiceName) -> Result {
        let mut free = self.future_mitms.iter_mut().filter(|entry| entry.is_none());
        *free.next().ok_or(sm::OUT_OF_SERVICES)? = Some(name);
        Ok(())
    }

    /// Lets the clients of a service wait, which does not have to exist yet.
    pub fn declare_future_mitm(&mut self, client: u64, name: ServiceName) -> Result {
        check_name(name)?;
        self.check_access(client, name, Access::Host)?;
        if self.mitm(name).is_some() || self.has_future_mitm(name) {
            return Err(sm::ALREADY_REGISTERED);
        }
        self.add_future_mitm(name)
    }

    /// Ends what [`Self::declare_future_mitm`] or [`Self::install_mitm`] started. Clients may wait
    /// for it.
    pub fn clear_future_mitm(&mut self, client: u64, name: ServiceName) -> Result {
        check_name(name)?;
        self.check_access(client, name, Access::Host)?;
        self.service(name).ok_or(sm::NOT_REGISTERED)?;
        match self.mitm(name) {
            Some(mitm) if mitm.owner != client => return Err(sm::NOT_ALLOWED),
            None if !self.has_future_mitm(name) => return Err(sm::NOT_REGISTERED),
            _ => {}
        }
        for entry in &mut self.future_mitms {
            entry.take_if(|declared| *declared == name);
        }
        Ok(())
    }

    /// Tells a program in the middle about the client of the session that it just accepted, with a
    /// session of the real service. The next clients may wait for it.
    #[doc(alias = "AcknowledgeMitmSession")]
    pub fn acknowledge(
        &mut self,
        client: u64,
        name: ServiceName,
    ) -> Result<(MitmProcessInfo, OwnedHandle)> {
        check_name(name)?;
        self.check_client(client)?;
        self.service(name).ok_or(sm::NOT_REGISTERED)?;
        let mitm = self.mitm_mut(name).ok_or(sm::NOT_REGISTERED)?;
        if mitm.owner != client {
            return Err(sm::NOT_ALLOWED);
        }
        mitm.waiting.take().ok_or(sm::NOT_ALLOWED)
    }

    /// Makes the services in [`INITIALLY_DEFERRED`] available. Clients may wait for it.
    ///
    /// Returns whether this is the first time.
    pub fn end_initial_defers(&mut self) -> bool {
        !core::mem::replace(&mut self.has_ended_initial_defers, true)
    }
}

fn remove_mitm(mitms: &mut [Option<Mitm>], service: ServiceName) {
    for entry in mitms {
        entry.take_if(|mitm| mitm.service == service);
    }
}

#[cfg(test)]
mod tests;
