// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::collections::BTreeMap;

use ams_mitm::MitmQueryServiceClient;
use ams_os::Mutex;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_results::{sm, tipc};
use ams_sf::*;
use ams_sm::*;
use ams_svc_user::{OwnedHandle, connect_to_port, create_port, create_session, manage_named_port};

/// Starts a thread for a test.
pub fn spawn(main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = Box::leak(Box::new(ThreadStorage::<0x4000>::new()));
    let options = ThreadOptions::new("test", 16);
    storage.spawn(&options, main).unwrap()
}

#[derive(Default)]
struct Service {
    port: Option<OwnedHandle>,
    /// The port of the server in front, and the session for its queries.
    mitm: Option<(OwnedHandle, MitmQueryServiceClient<Session>)>,
    is_declared: bool,
    /// The client that waits until the server in front knows about it.
    waiting: Option<(MitmProcessInfo, OwnedHandle)>,
}

struct State {
    services: BTreeMap<[u8; 8], Service>,
    client: Option<MitmProcessInfo>,
}

/// A service manager for a simulated process. It belongs in a `static`.
///
/// Every service is of the same process, so a client only goes through the server in front of a
/// service when it comes from [`Self::connect_as`].
pub struct MockServices {
    server: TipcServer<1, 0x20, 0x10>,
    state: Mutex<State>,
}

impl Default for MockServices {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for MockServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockServices").finish_non_exhaustive()
    }
}

impl MockServices {
    pub const fn new() -> Self {
        Self {
            server: TipcServer::new(),
            state: Mutex::new(State {
                services: BTreeMap::new(),
                client: None,
            }),
        }
    }

    /// Starts a thread that answers until the simulation ends.
    pub fn start(&'static self) {
        let port = manage_named_port(c"sm:", 0x20).unwrap().unwrap();
        let object = Object::<dyn IUserInterface>::from_static(self);
        self.server.register_object(0, port, object);
        std::mem::forget(spawn(|| self.server.run(0)));
    }

    /// Starts a thread that serves an object under a name until the simulation ends.
    pub fn serve<I, const SESSIONS: usize, const POINTER_BUFFER: usize>(
        &self,
        name: ServiceName,
        server: &'static ServerManager<1, SESSIONS, POINTER_BUFFER>,
        object: Object<I>,
    ) where
        I: ?Sized + Interface<Protocol = Cmif>,
    {
        let services = ServiceManager::open().unwrap();
        let port = services.register_service(name, SESSIONS as u32, false);
        server.register_object(port.unwrap(), object);
        std::mem::forget(spawn(|| server.run()));
    }

    /// Connects to a service as a certain program.
    ///
    /// Only one thread may do this at a time, while no other one connects to anything.
    pub fn connect_as(&self, name: ServiceName, client: MitmProcessInfo) -> Session {
        let services = ServiceManager::open().unwrap();
        services.wait_mitm(name).unwrap();
        self.state.lock().client = Some(client);
        let session = services.get_service(name);
        self.state.lock().client = None;
        Session::new(session.unwrap()).unwrap()
    }

    fn with<R>(&self, name: ServiceName, action: impl FnOnce(&mut Service) -> R) -> R {
        let mut state = self.state.lock();
        action(state.services.entry(name.0).or_default())
    }
}

impl IUserInterface for MockServices {
    fn register_client(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn get_service(&self, name: ServiceName) -> Result<OutMoveHandle> {
        let mut state = self.state.lock();
        let client = state.client;
        let service = state.services.entry(name.0).or_default();
        let Some(port) = &service.port else {
            return Err(tipc::REQUEST_DEFERRED);
        };
        if service.is_declared || service.waiting.is_some() {
            return Err(tipc::REQUEST_DEFERRED);
        }
        if let (Some((mitm, query)), Some(client)) = (&service.mitm, client)
            && query.should_mitm(client)?
        {
            service.waiting = Some((client, connect_to_port(port.raw())?));
            return connect_to_port(mitm.raw()).map(Into::into);
        }
        connect_to_port(port.raw()).map(Into::into)
    }

    fn register_service(&self, name: ServiceName, sessions: u32, _: bool) -> Result<OutMoveHandle> {
        let (server, client) = create_port(sessions as i32, false, None)?;
        self.with(name, |service| service.port = Some(client));
        self.server.resume_deferred();
        Ok(server.into())
    }

    fn unregister_service(&self, name: ServiceName) -> Result {
        self.with(name, |service| service.port = None);
        Ok(())
    }

    fn detach_client(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn install_mitm(&self, name: ServiceName) -> Result<(OutMoveHandle, OutMoveHandle)> {
        let (port, client) = create_port(0x20, false, None)?;
        let (query, asking) = create_session(false, 0)?;
        // The other end only answers later, so nothing can be asked about the session here.
        let asking = Session::without_pointer_buffer(asking);
        self.with(name, |service| service.mitm = Some((client, asking.into())));
        self.server.resume_deferred();
        Ok((port.into(), query.into()))
    }

    fn uninstall_mitm(&self, name: ServiceName) -> Result {
        self.with(name, |service| service.mitm = None);
        Ok(())
    }

    fn acknowledge_mitm_session(
        &self,
        name: ServiceName,
    ) -> Result<(MitmProcessInfo, OutMoveHandle)> {
        let waiting = self.with(name, |service| service.waiting.take());
        let (client, session) = waiting.ok_or(sm::NOT_ALLOWED)?;
        self.server.resume_deferred();
        Ok((client, session.into()))
    }

    fn has_mitm(&self, name: ServiceName) -> Result<bool> {
        Ok(self.with(name, |service| service.mitm.is_some()))
    }

    fn wait_mitm(&self, name: ServiceName) -> Result {
        match self.has_mitm(name)? {
            true => Ok(()),
            false => Err(tipc::REQUEST_DEFERRED),
        }
    }

    fn declare_future_mitm(&self, name: ServiceName) -> Result {
        self.with(name, |service| service.is_declared = true);
        Ok(())
    }

    fn clear_future_mitm(&self, name: ServiceName) -> Result {
        self.with(name, |service| service.is_declared = false);
        self.server.resume_deferred();
        Ok(())
    }

    fn has_service(&self, name: ServiceName) -> Result<bool> {
        Ok(self.with(name, |service| service.port.is_some()))
    }

    fn wait_service(&self, name: ServiceName) -> Result {
        match self.has_service(name)? {
            true => Ok(()),
            false => Err(tipc::REQUEST_DEFERRED),
        }
    }
}
