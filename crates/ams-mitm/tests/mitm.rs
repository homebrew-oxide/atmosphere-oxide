// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A service, a server in front of it, and a small service manager that connects both.

use ams_mitm::{MitmQueryServiceClient, QueryServer, pm};
use ams_os::Mutex;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION;
use ams_results::{sf, sm, tipc};
use ams_sf::*;
use ams_sm::*;
use ams_svc_user::simulation::{self, PROCESS_ID};
use ams_svc_user::{OwnedHandle, connect_to_port, create_port, create_session, manage_named_port};

const NAME: ServiceName = ServiceName::new("example");
const SESSIONS: usize = 4;

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn spawn(main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = shared(ThreadStorage::<0x4000>::new());
    storage
        .spawn(&ThreadOptions::new("test", 16), main)
        .unwrap()
}

#[derive(Default)]
struct State {
    service: Option<OwnedHandle>,
    /// The port of the server between, and the session for the questions.
    mitm: Option<(OwnedHandle, MitmQueryServiceClient<Session>)>,
    is_declared: bool,
    /// The client that waits for the acknowledgement.
    waiting: Option<(MitmProcessInfo, OwnedHandle)>,
    program_id: u64,
}

struct Services {
    server: TipcServer<1, 8, 0x10>,
    state: Mutex<State>,
}

impl IUserInterface for Services {
    fn register_client(&self, _client: ClientProcessId) -> Result {
        Ok(())
    }

    fn get_service(&self, name: ServiceName) -> Result<OutMoveHandle> {
        assert_eq!(name, NAME);
        let mut state = self.state.lock();
        let state = &mut *state;
        let Some(service) = &state.service else {
            return Err(tipc::REQUEST_DEFERRED);
        };
        if state.is_declared || state.waiting.is_some() {
            return Err(tipc::REQUEST_DEFERRED);
        }
        let info = MitmProcessInfo {
            process_id: PROCESS_ID,
            program_id: state.program_id,
            override_status: OverrideStatus::default(),
        };
        if let Some((port, query)) = &state.mitm
            && query.should_mitm(info)?
        {
            state.waiting = Some((info, connect_to_port(service.raw())?));
            return connect_to_port(port.raw()).map(Into::into);
        }
        connect_to_port(service.raw()).map(Into::into)
    }

    fn register_service(
        &self,
        _: ServiceName,
        max_sessions: u32,
        _: bool,
    ) -> Result<OutMoveHandle> {
        let (server, client) = create_port(max_sessions as i32, false, None)?;
        self.state.lock().service = Some(client);
        self.server.resume_deferred();
        Ok(server.into())
    }

    fn unregister_service(&self, _: ServiceName) -> Result {
        self.state.lock().service = None;
        Ok(())
    }

    fn detach_client(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn install_mitm(&self, _: ServiceName) -> Result<(OutMoveHandle, OutMoveHandle)> {
        let (port, client) = create_port(SESSIONS as i32, false, None)?;
        let (query, asking) = create_session(false, 0)?;
        // The other end only answers later, so nothing can be asked about the session here.
        let asking = Session::without_pointer_buffer(asking);
        self.state.lock().mitm = Some((client, asking.into()));
        Ok((port.into(), query.into()))
    }

    fn uninstall_mitm(&self, _: ServiceName) -> Result {
        self.state.lock().mitm = None;
        Ok(())
    }

    fn acknowledge_mitm_session(&self, _: ServiceName) -> Result<(MitmProcessInfo, OutMoveHandle)> {
        let (info, session) = self.state.lock().waiting.take().ok_or(sm::NOT_ALLOWED)?;
        self.server.resume_deferred();
        Ok((info, session.into()))
    }

    fn has_mitm(&self, _: ServiceName) -> Result<bool> {
        Ok(self.state.lock().mitm.is_some())
    }

    fn wait_mitm(&self, _: ServiceName) -> Result {
        Ok(())
    }

    fn declare_future_mitm(&self, _: ServiceName) -> Result {
        self.state.lock().is_declared = true;
        Ok(())
    }

    fn clear_future_mitm(&self, _: ServiceName) -> Result {
        self.state.lock().is_declared = false;
        self.server.resume_deferred();
        Ok(())
    }

    fn has_service(&self, _: ServiceName) -> Result<bool> {
        Ok(self.state.lock().service.is_some())
    }

    fn wait_service(&self, _: ServiceName) -> Result {
        Ok(())
    }
}

interface! {
    trait IReal(0x1234_5678) => RealClient {
        [0] fn double(&self, value: u32) -> Result<u32>;
        [1] fn client(&self, client: ClientProcessId, value: u32) -> Result<(u64, u32)>;
    }
}

struct Real;

impl IReal for Real {
    fn double(&self, value: u32) -> Result<u32> {
        Ok(value * 2)
    }

    fn client(&self, client: ClientProcessId, value: u32) -> Result<(u64, u32)> {
        Ok((client.0, value))
    }
}

mitm_interface! {
    trait ISpy(0x1234_5678) => SpyClient {
        [0] fn double(&self, value: u32) -> Result<u32>;
    }
}

struct Spy {
    service: Object<ForwardSession>,
    client: MitmProcessInfo,
}

impl ISpy for Spy {
    fn double(&self, value: u32) -> Result<u32> {
        assert_eq!(
            (self.client.process_id, self.client.program_id),
            (PROCESS_ID, 1)
        );
        match value {
            0 => Err(SHOULD_FORWARD_TO_SESSION),
            _ => Ok(RealClient::from(self.service.clone()).double(value)? + 1),
        }
    }
}

static QUERIES: QueryServer<1> = QueryServer::new();
static FORWARDS: ObjectPool<ForwardSession, SESSIONS> = ObjectPool::new();
static SPIES: ObjectPool<Spy, SESSIONS> = ObjectPool::new();

fn accept() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)> {
    let (client, service) = ams_mitm::acknowledge(NAME, &FORWARDS)?;
    let spy = Spy {
        service: service.clone(),
        client,
    };
    let spy: Object<dyn ISpy> = SPIES.insert(spy).ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    Ok((spy.into(), service))
}

fn connect() -> RealClient<Session> {
    let services = ServiceManager::open().unwrap();
    let session = services.get_service(NAME).unwrap();
    Session::new(session).unwrap().into()
}

#[test]
fn changes_a_service_for_some_programs() {
    static MANAGER: Services = Services {
        server: TipcServer::new(),
        state: Mutex::new(State {
            service: None,
            mitm: None,
            is_declared: false,
            waiting: None,
            program_id: 1,
        }),
    };
    static REAL: ServerManager<1, SESSIONS> = ServerManager::new();
    static SERVER: ServerManager<1, SESSIONS> = ServerManager::new();

    simulation::run_shuffled(5, || {
        let port = manage_named_port(c"sm:", 8).unwrap().unwrap();
        MANAGER.server.register_object(
            0,
            port,
            Object::<dyn IUserInterface>::from_static(&MANAGER),
        );
        let manager = spawn(|| MANAGER.server.run(0));
        let services = ServiceManager::open().unwrap();
        services.declare_future_mitm(NAME).unwrap();
        let port = services.register_service(NAME, 4, false).unwrap();
        REAL.register_object(port, Object::<dyn IReal>::from_static(&Real));
        // This client has to wait until the other server is there.
        let client = spawn(|| assert_eq!(connect().double(21), Ok(43)));

        let threads = [spawn(|| QUERIES.run()), spawn(|| REAL.run())];
        let port = QUERIES
            .install(NAME, |client| client.program_id == 1)
            .unwrap();
        SERVER.register_mitm(port, accept);
        let server = spawn(|| SERVER.run());
        client.join();

        let clients: Vec<_> = (0..3)
            .map(|_| spawn(|| assert_eq!(connect().double(5), Ok(11))))
            .collect();
        clients.into_iter().for_each(JoinHandle::join);
        let client = connect();
        assert_eq!(client.double(0), Ok(0));
        assert_eq!(client.client(SendProcessId, 9), Ok((PROCESS_ID, 9)));
        drop(client);

        // Another program goes to the real service.
        MANAGER.state.lock().program_id = 2;
        assert_eq!(connect().double(5), Ok(10));

        assert_eq!(services.uninstall_mitm(NAME), Ok(()));
        assert_eq!(services.unregister_service(NAME), Ok(()));
        drop(services);
        QUERIES.request_stop();
        REAL.request_stop();
        SERVER.request_stop();
        MANAGER.server.request_stop();
        threads
            .into_iter()
            .chain([server, manager])
            .for_each(JoinHandle::join);
        assert_eq!((FORWARDS.len(), SPIES.len()), (0, 0));
        manage_named_port(c"sm:", 0).unwrap();
    });
}

struct Launcher;

impl pm::IPmInterface for Launcher {
    fn prepare_launch_program(
        &self,
        program: u64,
        status: OverrideStatus,
        app: bool,
    ) -> Result<u64> {
        Ok(program + status.keys_held + u64::from(app))
    }
}

#[test]
fn prepares_the_launch_of_programs() {
    static SERVER: ServerManager<0, 1> = ServerManager::new();

    simulation::run(|| {
        let object = Object::<dyn pm::IPmInterface>::from_static(&Launcher);
        let session = SERVER.connect(object).unwrap();
        let thread = spawn(|| SERVER.run());
        let client = pm::PmInterfaceClient::from(Session::new(session).unwrap());
        let status = OverrideStatus {
            keys_held: 0x20,
            flags: OverrideFlags::HBL,
        };
        assert_eq!(
            client.prepare_launch_program(0x100, status, true),
            Ok(0x121)
        );
        drop(client);
        SERVER.request_stop();
        thread.join();
    });
}
