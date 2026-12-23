// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client with a small service manager.

use std::collections::HashMap;

use ams_os::Mutex;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_results::{sm, svc, tipc};
use ams_sf::*;
use ams_sm::*;
use ams_svc_user::{OwnedHandle, connect_to_port, create_port, manage_named_port, simulation};

const NAME: ServiceName = ServiceName::new("example");
const MANAGER: ServiceName = ServiceName::new("sm:m");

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
    ports: HashMap<ServiceName, OwnedHandle>,
    clients: Vec<u64>,
    processes: Vec<(u64, u64, OverrideStatus, usize, usize)>,
    ended: bool,
}

struct Services {
    server: TipcServer<1, 8, 0x10>,
    state: Mutex<State>,
}

impl IUserInterface for Services {
    fn register_client(&self, client: ClientProcessId) -> Result {
        self.state.lock().clients.push(client.0);
        Ok(())
    }

    fn get_service(&self, name: ServiceName) -> Result<OutMoveHandle> {
        let state = self.state.lock();
        let port = state.ports.get(&name).ok_or(tipc::REQUEST_DEFERRED)?;
        connect_to_port(port.raw()).map(Into::into)
    }

    fn register_service(
        &self,
        name: ServiceName,
        max_sessions: u32,
        is_light: bool,
    ) -> Result<OutMoveHandle> {
        let mut state = self.state.lock();
        if state.ports.contains_key(&name) {
            return Err(sm::ALREADY_REGISTERED);
        }
        let (server, client) = create_port(max_sessions as i32, is_light, None)?;
        state.ports.insert(name, client);
        self.server.resume_deferred();
        Ok(server.into())
    }

    fn unregister_service(&self, name: ServiceName) -> Result {
        let port = self.state.lock().ports.remove(&name);
        port.map(drop).ok_or(sm::NOT_REGISTERED)
    }

    fn detach_client(&self, client: ClientProcessId) -> Result {
        let mut state = self.state.lock();
        let index = state.clients.iter().position(|&id| id == client.0);
        state.clients.remove(index.ok_or(sm::INVALID_CLIENT)?);
        Ok(())
    }

    fn install_mitm(&self, _name: ServiceName) -> Result<(OutMoveHandle, OutMoveHandle)> {
        let (server, client) = create_port(1, false, None)?;
        Ok((server.into(), client.into()))
    }

    fn uninstall_mitm(&self, _name: ServiceName) -> Result {
        Ok(())
    }

    fn acknowledge_mitm_session(
        &self,
        name: ServiceName,
    ) -> Result<(MitmProcessInfo, OutMoveHandle)> {
        let info = MitmProcessInfo {
            process_id: 0x51,
            program_id: 0x0100_0000_0000_1000,
            override_status: OverrideStatus {
                keys_held: 3,
                flags: OverrideFlags::HBL | OverrideFlags::ADDRESS_SPACE_64_BIT_39,
            },
        };
        Ok((info, self.get_service(name)?))
    }

    fn has_mitm(&self, name: ServiceName) -> Result<bool> {
        Ok(name != NAME)
    }

    fn wait_mitm(&self, _name: ServiceName) -> Result {
        Ok(())
    }

    fn declare_future_mitm(&self, _name: ServiceName) -> Result {
        Ok(())
    }

    fn clear_future_mitm(&self, _name: ServiceName) -> Result {
        Ok(())
    }

    fn has_service(&self, name: ServiceName) -> Result<bool> {
        Ok(self.state.lock().ports.contains_key(&name))
    }

    fn wait_service(&self, name: ServiceName) -> Result {
        match self.has_service(name)? {
            true => Ok(()),
            false => Err(tipc::REQUEST_DEFERRED),
        }
    }
}

impl IManagerInterface for Services {
    fn register_process(&self, _id: u64, _acid: InBuffer<'_>, _aci: InBuffer<'_>) -> Result {
        Err(sm::INVALID_CLIENT)
    }

    fn unregister_process(&self, process_id: u64) -> Result {
        self.state
            .lock()
            .processes
            .retain(|process| process.0 != process_id);
        Ok(())
    }

    fn end_initial_defers(&self) {
        self.state.lock().ended = true;
    }

    fn has_mitm(&self, name: ServiceName) -> Result<bool> {
        Ok(name == NAME)
    }

    fn register_process_with_override(
        &self,
        process_id: u64,
        program_id: u64,
        override_status: OverrideStatus,
        acid: InBuffer<'_>,
        aci: InBuffer<'_>,
    ) -> Result {
        let process = (
            process_id,
            program_id,
            override_status,
            acid.len(),
            aci.len(),
        );
        self.state.lock().processes.push(process);
        Ok(())
    }
}

interface! {
    trait IExample(0x1234_5678) => ExampleClient {
        [0] fn double(&self, value: u32) -> Result<u32>;
    }
}

struct Example;

impl IExample for Example {
    fn double(&self, value: u32) -> Result<u32> {
        Ok(value * 2)
    }
}

/// Starts the service manager. A client can already wait for it.
fn start() -> (&'static Services, JoinHandle) {
    let services = shared(Services {
        server: TipcServer::new(),
        state: Mutex::new(State::default()),
    });
    let port = manage_named_port(c"sm:", 8).unwrap().unwrap();
    let object = Object::<dyn IUserInterface>::from_static(services);
    services.server.register_object(0, port, object);
    (services, spawn(|| services.server.run(0)))
}

fn stop(services: &Services, thread: JoinHandle) {
    assert_eq!(services.state.lock().clients, []);
    services.state.lock().ports.clear();
    services.server.request_stop();
    thread.join();
    manage_named_port(c"sm:", 0).unwrap();
}

#[test]
fn connects_a_client_and_a_service() {
    static SERVER: ServerManager<1, 2> = ServerManager::new();

    simulation::run(|| {
        // The client asks before the service and even the service manager are there.
        let client = spawn(|| {
            let services = ServiceManager::open().unwrap();
            let session = Session::new(services.get_service(NAME).unwrap()).unwrap();
            assert_eq!(ExampleClient::from(session).double(21), Ok(42));
        });
        ams_svc_user::sleep_thread(1_000_000_000);
        let (manager, thread) = start();
        let services = ServiceManager::open().unwrap();
        assert_eq!(services.has_service(NAME), Ok(false));
        let port = services.register_service(NAME, 2, false).unwrap();
        assert_eq!(
            services.register_service(NAME, 2, false).map(drop),
            Err(sm::ALREADY_REGISTERED)
        );
        assert_eq!(services.has_service(NAME), Ok(true));
        assert_eq!(services.wait_service(NAME), Ok(()));
        SERVER.register_object(port, Object::<dyn IExample>::from_static(&Example));
        let server = spawn(|| SERVER.run());
        client.join();
        SERVER.request_stop();
        server.join();
        assert_eq!(services.unregister_service(NAME), Ok(()));
        assert_eq!(services.unregister_service(NAME), Err(sm::NOT_REGISTERED));
        drop(services);
        stop(manager, thread);
    });
}

#[test]
fn talks_to_the_manager_and_about_mitm() {
    simulation::run(|| {
        let (state, thread) = start();
        let services = ServiceManager::open().unwrap();
        let port = services.register_service(MANAGER, 2, false).unwrap();
        let object = Object::<dyn IManagerInterface>::from_static(state);
        let manager_server = shared(TipcServer::<1, 2>::new());
        manager_server.register_object(0, port, object);
        let manager_thread = spawn(|| manager_server.run(0));

        let manager = Manager::open(&services).unwrap();
        let status = OverrideStatus {
            keys_held: 1 << 40,
            flags: OverrideFlags::CHEAT_ENABLED,
        };
        assert_eq!(
            manager.register_process(7, 8, status, &[1; 30], &[2; 20]),
            Ok(())
        );
        assert_eq!(state.state.lock().processes, [(7, 8, status, 30, 20)]);
        assert_eq!(manager.unregister_process(7), Ok(()));
        assert!(state.state.lock().processes.is_empty());
        assert_eq!(manager.end_initial_defers(), Ok(()));
        assert!(state.state.lock().ended);
        assert_eq!(
            (manager.has_mitm(NAME), services.has_mitm(NAME)),
            (Ok(true), Ok(false))
        );

        let (_port, _query) = services.install_mitm(NAME).unwrap();
        assert_eq!(services.declare_future_mitm(NAME), Ok(()));
        assert_eq!(services.clear_future_mitm(NAME), Ok(()));
        assert_eq!(services.wait_mitm(NAME), Ok(()));
        let (info, session) = services.acknowledge_mitm_session(MANAGER).unwrap();
        assert_eq!(
            (info.process_id, info.program_id),
            (0x51, 0x0100_0000_0000_1000)
        );
        assert!(info.override_status.has_override_address_space());
        assert_eq!(services.uninstall_mitm(NAME), Ok(()));

        drop((session, manager));
        manager_server.request_stop();
        manager_thread.join();
        drop(services);
        stop(state, thread);
    });
}

#[test]
fn encodes_names() {
    assert_eq!(ServiceName::new("fsp-srv").0, *b"fsp-srv\0");
    assert_eq!(ServiceName::new("a name that is too long").0, *b"a name t");
    assert_eq!(ServiceName::new(""), ServiceName::INVALID);
    assert_eq!(format!("{:?}", ServiceName::new("sm:m")), "\"sm:m\"");
}

#[test]
fn a_full_service_manager_refuses_clients() {
    simulation::run(|| {
        let _port = manage_named_port(c"sm:", 1).unwrap().unwrap();
        let _session = ams_svc_user::connect_to_named_port(c"sm:").unwrap();
        assert_eq!(ServiceManager::open().map(drop), Err(svc::OUT_OF_SESSIONS));
    });
}
