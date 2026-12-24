// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Clients of the service manager with both protocols.
//!
//! The service manager is a static, so there is only one test.

use ams_os::thread::{self, JoinHandle, ThreadOptions, ThreadStorage};
use ams_results::{Error, Result, sm, svc};
use ams_sm::{Manager, OverrideStatus, ServiceManager, ServiceName};
use ams_svc_user::simulation::{self, PROCESS_ID};
use ams_svc_user::{
    Handle, OwnedHandle, accept_session, connect_to_named_port, send_sync_request,
    with_thread_local_region,
};
use ams_util::TimeSpan;

const NAME: ServiceName = ServiceName::new("example");

fn spawn(main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage: &ThreadStorage<0x4000> = Box::leak(Box::new(ThreadStorage::new()));
    storage
        .spawn(&ThreadOptions::new("test", 16), main)
        .unwrap()
}

fn send(session: &OwnedHandle, request: &[u32]) -> Result<[u32; 10]> {
    with_thread_local_region(|region| region.message_buffer().write(0, request));
    // SAFETY: The requests refer to no memory.
    #[allow(unsafe_code)]
    unsafe { send_sync_request(session.raw()) }?;
    let mut reply = [0; 10];
    with_thread_local_region(|region| region.message_buffer().read(0, &mut reply));
    Ok(reply)
}

const IN_MAGIC: u32 = u32::from_le_bytes(*b"SFCI");
const OUT_MAGIC: u32 = u32::from_le_bytes(*b"SFCO");

fn words(name: ServiceName) -> [u32; 2] {
    let (words, _) = name.0.as_chunks();
    [words[0], words[1]].map(u32::from_le_bytes)
}

fn with_process_id(tag: u32, command: u32) -> [u32; 14] {
    [
        tag,
        0x8000_000A,
        1,
        0,
        0,
        0,
        0,
        0,
        IN_MAGIC,
        0,
        command,
        0,
        0,
        0,
    ]
}

fn with_name(tag: u32, command: u32, name: ServiceName) -> [u32; 12] {
    let [first, second] = words(name);
    [tag, 0xA, 0, 0, IN_MAGIC, 0, command, 0, first, second, 0, 0]
}

fn register_service(name: ServiceName, max_sessions: u32) -> [u32; 14] {
    let [first, second] = words(name);
    [
        4,
        0xC,
        0,
        0,
        IN_MAGIC,
        0,
        2,
        0,
        first,
        second,
        0,
        max_sessions,
        0,
        0,
    ]
}

/// Returns the handle in the reply.
fn received(reply: [u32; 10]) -> Result<OwnedHandle> {
    assert_eq!((reply[0], reply[1], reply[2]), (0, 0x8000_0004, 0x20));
    assert_eq!((reply[4], reply[5], reply[7]), (OUT_MAGIC, 0, 0));
    if let Err(error) = Error::check(reply[6]) {
        assert_eq!(reply[3], 0);
        return Err(error);
    }
    // SAFETY: The reply moved the handle to this process.
    #[allow(unsafe_code)]
    Ok(unsafe { OwnedHandle::from_raw(Handle(reply[3])) })
}

fn old_protocol() {
    const REPLY: [u32; 8] = [0, 6, 0, 0, OUT_MAGIC, 0, 0, 0];
    let session = connect_to_named_port(c"sm:").unwrap();

    let pointer_buffer_size = [5, 8, 0, 0, IN_MAGIC, 0, 3, 0, 0, 0];
    let reply = send(&session, &pointer_buffer_size).unwrap();
    assert_eq!(reply[..9], [0, 7, 0, 0, OUT_MAGIC, 0, 0, 0, 0]);

    let result = received(send(&session, &with_name(4, 1, NAME)).unwrap());
    assert_eq!(result.unwrap_err(), sm::INVALID_CLIENT);
    assert_eq!(send(&session, &with_process_id(4, 0)).unwrap()[..8], REPLY);

    // The first request waits for the second one.
    let waiting = spawn(|| {
        let session = connect_to_named_port(c"sm:").unwrap();
        assert_eq!(send(&session, &with_process_id(6, 0)).unwrap()[..8], REPLY);
        let mut get_service = with_name(6, 1, NAME);
        get_service[1] |= 1 << 14;
        assert!(received(send(&session, &get_service).unwrap()).is_ok());
        // Otherwise the services of the process would go away with the session.
        assert_eq!(send(&session, &with_process_id(6, 4)).unwrap()[..8], REPLY);
    });
    thread::sleep(TimeSpan::from_millis(1));
    let port = received(send(&session, &register_service(NAME, 2)).unwrap()).unwrap();
    waiting.join();
    assert!(accept_session(port.raw()).is_ok());

    let result = received(send(&session, &register_service(NAME, 2)).unwrap());
    assert_eq!(result.unwrap_err(), sm::ALREADY_REGISTERED);
    for expected in [Ok(()), Err(sm::NOT_REGISTERED)] {
        let reply = send(&session, &with_name(4, 3, NAME)).unwrap();
        let result = Error::raw_result(expected);
        assert_eq!(reply, [0, 8, 0, 0, OUT_MAGIC, 0, result, 0, 0, 0]);
    }
    assert_eq!(send(&session, &with_process_id(4, 4)).unwrap()[..8], REPLY);
    let result = received(send(&session, &with_name(4, 1, NAME)).unwrap());
    assert_eq!(result.unwrap_err(), sm::INVALID_CLIENT);
}

fn unknown_requests_close_the_session() {
    let mut with_descriptor = with_name(4, 1, NAME);
    with_descriptor[0] |= 1 << 16;
    let mut with_handle = with_process_id(4, 0);
    with_handle[2] |= 1 << 1;
    let mut with_unknown_bits = with_name(4, 1, NAME);
    with_unknown_bits[1] |= 1 << 14;
    let requests: [&[u32]; 8] = [
        &with_unknown_bits,
        &with_name(4, 2, NAME),
        &with_name(3, 1, NAME),
        &with_process_id(4, 1),
        &with_handle,
        &with_descriptor,
        &[0x10 + 99, 0],
        &[4, 0xB, 0, 0, IN_MAGIC, 0, 1, 0, 0, 0, 0, 0, 0],
    ];
    for request in requests {
        let session = connect_to_named_port(c"sm:").unwrap();
        assert_eq!(send(&session, request), Err(svc::SESSION_CLOSED));
    }
}

fn new_protocol() {
    let services = ServiceManager::open().unwrap();
    let manager = Manager::open(&services).unwrap();
    // There is only one process manager.
    let result = services.get_service(ServiceName::new("sm:m"));
    assert_eq!(result.unwrap_err(), sm::OUT_OF_SESSIONS);

    let status = OverrideStatus::default();
    let everything = [0, b'*', 0x80, b'*'];
    let register = |acid: &[u8], aci: &[u8]| manager.register_process(9, 1, status, acid, aci);
    assert_eq!(register(&[], &everything), Err(sm::NOT_ALLOWED));
    assert_eq!(register(&everything, &everything), Ok(()));
    assert_eq!(manager.unregister_process(9), Ok(()));
    assert_eq!(manager.unregister_process(9), Err(sm::INVALID_CLIENT));
    let result = manager.has_mitm(ServiceName::INVALID);
    assert_eq!(result, Err(sm::INVALID_SERVICE_NAME));

    // The file system has to wait for the end of the startup.
    let files = ServiceName::new("fsp-srv");
    let waiting = [NAME, files].map(|name| {
        spawn(move || {
            let services = ServiceManager::open().unwrap();
            services.wait_service(name).unwrap();
            assert!(services.get_service(name).is_ok());
        })
    });
    let host = ServiceManager::open().unwrap();
    let _port = host.register_service(NAME, 2, false).unwrap();
    let _files = host.register_service(files, 2, false).unwrap();
    thread::sleep(TimeSpan::from_millis(1));
    assert_eq!(manager.end_initial_defers(), Ok(()));
    waiting.into_iter().for_each(JoinHandle::join);

    // A program in the middle is not the client of itself.
    let waiting = spawn(|| ServiceManager::open().unwrap().wait_mitm(NAME).unwrap());
    let (_mitm, _query) = host.install_mitm(NAME).unwrap();
    waiting.join();
    assert_eq!(manager.has_mitm(NAME), Ok(true));
    assert_eq!(host.clear_future_mitm(NAME), Ok(()));
    assert!(services.get_service(NAME).is_ok());
    let result = host.acknowledge_mitm_session(NAME);
    assert_eq!(result.unwrap_err(), sm::NOT_ALLOWED);
    assert_eq!(host.uninstall_mitm(NAME), Ok(()));
    assert_eq!(host.unregister_service(NAME), Ok(()));
}

/// A client that ends without a word loses its services.
fn removes_the_services_of_lost_clients() {
    let services = ServiceManager::open().unwrap();
    let session = connect_to_named_port(c"sm:").unwrap();
    send(&session, &with_process_id(4, 0)).unwrap();
    let _port = received(send(&session, &register_service(NAME, 1)).unwrap()).unwrap();
    assert_eq!(services.has_service(NAME), Ok(true));
    drop(session);
    thread::sleep(TimeSpan::from_millis(1));
    assert_eq!(services.has_service(NAME), Ok(false));
}

fn serves_many_clients() {
    for _ in 0..3 {
        let clients: Vec<_> = (0..0x57).map(|_| ServiceManager::open().unwrap()).collect();
        for client in &clients {
            assert_eq!(client.has_service(NAME), Ok(false));
        }
        assert!(connect_to_named_port(c"sm:").is_err());
        drop(clients);
        thread::sleep(TimeSpan::from_millis(1));
    }
}

#[test]
fn serves_clients() {
    simulation::run(|| {
        ams_sm_server::initialize(PROCESS_ID..=PROCESS_ID);
        for worker in 0..ams_sm_server::WORKERS {
            // The service manager never ends, and nor do its threads.
            drop(spawn(move || ams_sm_server::run(worker)));
        }
        old_protocol();
        unknown_requests_close_the_session();
        new_protocol();
        removes_the_services_of_lost_clients();
        serves_many_clients();
    });
}
