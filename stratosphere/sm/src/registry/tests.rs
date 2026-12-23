// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_mitm::IMitmQueryService;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_sf::{Object, ServerManager};
use ams_svc_user::simulation;

use super::*;

const INITIAL: u64 = 1;
const PROGRAM: u64 = 0x0100_0000_0000_1000;
const NAME: ServiceName = ServiceName::new("example");

/// Allows to use and to offer every service.
const EVERYTHING: &[u8] = &[0, b'*', 0x80, b'*'];

fn registry() -> Box<Registry> {
    let mut registry = Box::new(Registry::new());
    registry.set_initial_processes(INITIAL..=3);
    registry
}

fn register(registry: &mut Registry, id: u64, program_id: u64, wanted: &[u8]) -> Result {
    let status = OverrideStatus {
        keys_held: id,
        ..OverrideStatus::default()
    };
    registry.register_process(id, program_id, status, EVERYTHING, wanted)
}

#[test]
fn checks_programs() {
    let mut registry = registry();
    let mut register = |id, wanted: &[u8]| register(&mut registry, id, PROGRAM, wanted);
    assert_eq!(register(9, &[0; 0x201]), Err(sm::TOO_LARGE_ACCESS_CONTROL));
    assert_eq!(register(9, &[]), Err(sm::NOT_ALLOWED));
    for id in 0..MAX_PROCESSES as u64 {
        assert_eq!(register(10 + id, EVERYTHING), Ok(()));
    }
    assert_eq!(register(9, &[]), Err(sm::OUT_OF_PROCESSES));
    assert_eq!(registry.unregister_process(9), Err(sm::INVALID_CLIENT));
    assert_eq!(registry.unregister_process(10), Ok(()));
    assert_eq!(registry.unregister_process(10), Err(sm::INVALID_CLIENT));
    let status = OverrideStatus::default();
    let result = registry.register_process(9, PROGRAM, status, &[0, b'a'][..], &[0, b'b'][..]);
    assert_eq!(result, Err(sm::NOT_ALLOWED));
}

#[test]
fn checks_names() {
    let registry = registry();
    for name in [*b"\0\0\0\0\0\0\0\0", *b"\0ab\0\0\0\0\0", *b"ab\0c\0\0\0\0"] {
        let result = registry.has_service(ServiceName(name));
        assert_eq!(result, Err(sm::INVALID_SERVICE_NAME));
    }
    for name in [*b"a\0\0\0\0\0\0\0", *b"abcdefgh"] {
        assert_eq!(registry.has_service(ServiceName(name)), Ok(false));
        let result = registry.wait_service(ServiceName(name));
        assert_eq!(result, Err(tipc::REQUEST_DEFERRED));
    }
}

#[test]
fn connects_clients_with_services() {
    simulation::run(|| {
        let handles = simulation::open_handles();
        let mut registry = registry();
        let host = b"\x86example";
        let client = b"\x06example";
        assert_eq!(register(&mut registry, 10, PROGRAM, host), Ok(()));
        assert_eq!(register(&mut registry, 11, PROGRAM, client), Ok(()));

        let connect = |registry: &mut Registry, id| registry.connect(id, NAME).map(drop);
        assert_eq!(connect(&mut registry, 9), Err(sm::INVALID_CLIENT));
        assert_eq!(connect(&mut registry, 10), Err(sm::NOT_ALLOWED));
        assert_eq!(connect(&mut registry, 11), Err(tipc::REQUEST_DEFERRED));

        let host = |registry: &mut Registry, id| registry.register_service(id, NAME, 1, false);
        assert_eq!(host(&mut registry, 9).unwrap_err(), sm::INVALID_CLIENT);
        assert_eq!(host(&mut registry, 11).unwrap_err(), sm::NOT_ALLOWED);
        let port = host(&mut registry, 10).unwrap();
        let result = host(&mut registry, INITIAL);
        assert_eq!(result.unwrap_err(), sm::ALREADY_REGISTERED);

        let session = registry.connect(11, NAME).unwrap();
        assert_eq!(connect(&mut registry, INITIAL), Err(sm::OUT_OF_SESSIONS));

        let mut unregister = |id| registry.unregister_service(id, NAME);
        assert_eq!(unregister(9), Err(sm::INVALID_CLIENT));
        assert_eq!(unregister(11), Err(sm::NOT_ALLOWED));
        assert_eq!(unregister(10), Ok(()));
        assert_eq!(unregister(10), Err(sm::NOT_REGISTERED));
        assert_eq!(connect(&mut registry, 11), Err(tipc::REQUEST_DEFERRED));
        drop((port, session));
        assert_eq!(simulation::open_handles(), handles);
    });
}

#[test]
fn limits_the_number_of_services() {
    simulation::run(|| {
        let handles = simulation::open_handles();
        let mut registry = registry();
        let name = |index: usize| ServiceName::new(&index.to_string());
        for index in 0..MAX_SERVICES {
            let owner = INITIAL + index as u64 % 2;
            assert!(
                registry
                    .register_service(owner, name(index), 1, false)
                    .is_ok()
            );
        }
        let result = registry.register_service(INITIAL, NAME, 1, false);
        assert_eq!(result.unwrap_err(), sm::OUT_OF_SERVICES);
        registry.disconnect(INITIAL);
        assert_eq!(registry.has_service(name(0)), Ok(false));
        assert_eq!(registry.has_service(name(1)), Ok(true));
        registry.disconnect(INITIAL + 1);
        assert_eq!(simulation::open_handles(), handles);
    });
}

#[test]
fn some_services_are_not_there_until_the_system_is_ready() {
    simulation::run(|| {
        let mut registry = registry();
        let name = ServiceName::new("fsp-srv");
        let _port = registry.register_service(INITIAL, name, 2, false).unwrap();
        assert_eq!(registry.has_service(name), Ok(true));
        let result = registry.connect(INITIAL, name);
        assert_eq!(result.unwrap_err(), tipc::REQUEST_DEFERRED);
        assert!(registry.end_initial_defers());
        assert!(registry.connect(INITIAL, name).is_ok());
        assert!(!registry.end_initial_defers());
    });
}

/// Wants the clients with an even ID.
struct Query;

impl IMitmQueryService for Query {
    fn should_mitm(&self, client: MitmProcessInfo) -> Result<bool> {
        assert_eq!(client.override_status.keys_held, client.process_id);
        Ok(client.process_id.is_multiple_of(2))
    }
}

fn answer_queries(session: OwnedHandle) -> (&'static ServerManager<0, 1>, JoinHandle) {
    let server: &ServerManager<0, 1> = Box::leak(Box::new(ServerManager::new()));
    let query = Object::<dyn IMitmQueryService>::from_static(&Query);
    server.add_session(session, query).unwrap();
    let storage: &ThreadStorage<0x4000> = Box::leak(Box::new(ThreadStorage::new()));
    let options = ThreadOptions::new("query", 16);
    (server, storage.spawn(&options, || server.run()).unwrap())
}

#[test]
fn puts_programs_between_services_and_clients() {
    simulation::run(|| {
        let handles = simulation::open_handles();
        let mut registry = registry();
        for (id, program_id) in [
            (10, PROGRAM),
            (12, PROGRAM + 2),
            (13, PROGRAM + 3),
            (14, SystemProgramId::CREPORT.0),
            (20, AtmosphereProgramId::MITM.0),
        ] {
            assert_eq!(register(&mut registry, id, program_id, EVERYTHING), Ok(()));
        }
        let result = registry.install_mitm(20, NAME);
        assert_eq!(result.unwrap_err(), tipc::REQUEST_DEFERRED);
        assert_eq!(
            registry.clear_future_mitm(20, NAME),
            Err(sm::NOT_REGISTERED)
        );
        let service = registry.register_service(10, NAME, 4, false).unwrap();
        assert_eq!(
            registry.clear_future_mitm(20, NAME),
            Err(sm::NOT_REGISTERED)
        );
        assert_eq!(registry.uninstall_mitm(20, NAME), Err(sm::NOT_REGISTERED));
        assert_eq!(
            registry.acknowledge(20, NAME).unwrap_err(),
            sm::NOT_REGISTERED
        );

        assert_eq!(registry.wait_mitm(NAME), Err(tipc::REQUEST_DEFERRED));
        let (port, query) = registry.install_mitm(20, NAME).unwrap();
        assert_eq!(registry.wait_mitm(NAME), Ok(()));
        let result = registry.install_mitm(20, NAME);
        assert_eq!(result.unwrap_err(), sm::ALREADY_REGISTERED);
        let result = registry.declare_future_mitm(20, NAME);
        assert_eq!(result, Err(sm::ALREADY_REGISTERED));
        let (server, thread) = answer_queries(query);

        // Nobody gets a session before the program is ready.
        let result = registry.connect(12, NAME);
        assert_eq!(result.unwrap_err(), tipc::REQUEST_DEFERRED);
        assert_eq!(registry.clear_future_mitm(10, NAME), Err(sm::NOT_ALLOWED));
        assert_eq!(registry.clear_future_mitm(20, NAME), Ok(()));

        let accept = |port: &OwnedHandle| ams_svc_user::accept_session(port.raw()).ok();
        // Only the client with the even ID goes through the program.
        for client in [13, 14, 20] {
            let session = registry.connect(client, NAME).unwrap();
            assert!(accept(&port).is_none() && accept(&service).is_some());
            drop(session);
        }
        assert_eq!(registry.acknowledge(20, NAME).unwrap_err(), sm::NOT_ALLOWED);
        let session = registry.connect(12, NAME).unwrap();
        assert!(accept(&port).is_some() && accept(&service).is_some());

        // The next client waits for the acknowledgement.
        let result = registry.connect(13, NAME);
        assert_eq!(result.unwrap_err(), tipc::REQUEST_DEFERRED);
        assert_eq!(registry.acknowledge(10, NAME).unwrap_err(), sm::NOT_ALLOWED);
        // The client can end before the program gets to know it.
        assert_eq!(registry.unregister_process(12), Ok(()));
        let (client, forward) = registry.acknowledge(20, NAME).unwrap();
        assert_eq!((client.process_id, client.program_id), (12, PROGRAM + 2));
        assert_eq!(registry.acknowledge(20, NAME).unwrap_err(), sm::NOT_ALLOWED);
        drop((registry.connect(13, NAME).unwrap(), session, forward));

        assert_eq!(registry.uninstall_mitm(10, NAME), Err(sm::NOT_ALLOWED));
        assert_eq!(registry.uninstall_mitm(20, NAME), Ok(()));
        assert_eq!(registry.has_mitm(NAME), Ok(false));
        server.request_stop();
        thread.join();
        drop((port, service, registry));
        assert_eq!(simulation::open_handles(), handles);
    });
}

#[test]
fn programs_can_announce_that_they_will_be_in_the_middle() {
    simulation::run(|| {
        let mut registry = registry();
        assert_eq!(registry.declare_future_mitm(INITIAL, NAME), Ok(()));
        let result = registry.declare_future_mitm(INITIAL, NAME);
        assert_eq!(result, Err(sm::ALREADY_REGISTERED));
        let _service = registry.register_service(2, NAME, 1, false).unwrap();
        let result = registry.connect(3, NAME);
        assert_eq!(result.unwrap_err(), tipc::REQUEST_DEFERRED);
        assert_eq!(registry.clear_future_mitm(INITIAL, NAME), Ok(()));
        assert!(registry.connect(3, NAME).is_ok());

        for index in 0..MAX_MITMS {
            let name = ServiceName::new(&index.to_string());
            assert_eq!(registry.declare_future_mitm(INITIAL, name), Ok(()));
        }
        let result = registry.install_mitm(INITIAL, NAME);
        assert_eq!(result.unwrap_err(), sm::OUT_OF_SERVICES);
        assert_eq!(registry.has_mitm(NAME), Ok(false));
    });
}
