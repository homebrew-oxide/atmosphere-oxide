// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Clients of a service that go through another server.

mod common;

use ams_results::{fs, sf, svc};
use ams_sf::*;
use ams_svc_user::{connect_to_port, create_port, simulation};

use common::mitm::*;
use common::*;

fn with_session(test: impl FnOnce(&MitmFixture, Session)) {
    simulation::run(|| {
        let fixture = MitmFixture::new();
        let session = Session::new(fixture.connect()).unwrap();
        test(&fixture, session);
        fixture.stop();
    });
}

const RANGE: Range = Range { offset: 1, size: 2 };

/// What both kinds of sessions have in common.
fn check_commands<C: Connection>(client: &ExampleClient<C>) {
    // Changed, left to the real service by the command, and unknown to the server between.
    let changed = client.values(0xFF, 1, true, 1, RANGE, 7);
    assert_eq!(changed, Ok((true, RANGE, 7, 0xFF)));
    let real = client.values(1, 1, true, 1, RANGE, 7);
    assert_eq!(real, Ok((false, RANGE, 8, 6)));
    assert_eq!(client.fail(), Err(fs::SD_CARD_NOT_PRESENT));
    // The kernel adds the process ID, and the forwarded one is what the real service sees.
    assert_eq!(
        client.applet(AppletResourceUserId(PROCESS_ID)),
        Ok(PROCESS_ID)
    );
    assert_eq!(client.client(SendProcessId, 1), Ok((CLIENT_ID, 2)));

    let mut output = [0; 0x30];
    assert_eq!(client.reverse(&[1, 2, 3], &mut output), Ok(3));
    assert_eq!(output[..4], [3, 2, 1, 0]);
    assert_eq!(client.reverse_pointer(&[4, 5, 6], &mut output), Ok(3));
    assert_eq!(output[..4], [6, 5, 4, 0]);
    // Small buffers go through the pointer buffers of both servers, and large ones are mapped.
    for size in [0x30, 0x700, 0x3000] {
        let input: Vec<u8> = (0..size).map(|index| index as u8).collect();
        let mut output = vec![0; size];
        assert_eq!(client.reverse_auto(&input, 0, &mut output), Ok(size as u64));
        assert!(output.iter().eq(input.iter().rev()));
        assert_eq!(
            client.reverse_auto(&input, 0x55, &mut output),
            Ok(size as u64)
        );
        assert!(output.iter().all(|&byte| byte == 0x55));
    }
    let mut path = Path::new("");
    assert_eq!(client.path(&Path::new("/a/b"), &mut path), Ok(4));
    assert_eq!(path, Path::new("/A/B"));
}

#[test]
fn changes_some_commands_and_forwards_the_others() {
    with_session(|_, session| check_commands(&ExampleClient::from(&session)));
}

#[test]
fn forwards_handles() {
    with_session(|_, session| {
        let client = ExampleClient::from(&session);
        let before = simulation::open_handles();
        assert!(client.copy_handle(true).unwrap().is_some());
        assert!(client.copy_handle(false).unwrap().is_some());
        assert!(client.move_handle().unwrap().0.is_some());
        assert_eq!(simulation::open_handles(), before);

        // The command already has the handles, so nobody can forward the request any more.
        let (event, _) = ams_svc_user::create_event().unwrap();
        let result = client.take_handles(event.raw(), event.raw(), 1);
        assert_eq!(result, Err(svc::SESSION_CLOSED));
    });
}

#[test]
fn replaces_objects() {
    with_session(|_, session| {
        let client = ExampleClient::from(&session);
        let (value, fast) = client.counter(10).unwrap();
        assert_eq!((value, fast.as_ref().unwrap().add(3)), (4, Ok(16)));
        let (value, real) = client.counter(0).unwrap();
        assert_eq!((value, real.as_ref().unwrap().add(3)), (3, Ok(3)));
        assert_eq!(COUNTERS.len(), 2);
        drop((fast, real));
        ams_svc_user::sleep_thread(1);
        assert_eq!(COUNTERS.len(), 0);
    });
}

#[test]
fn clones_sessions() {
    with_session(|_, session| {
        let copy = session.try_clone().unwrap();
        drop(session);
        check_commands(&ExampleClient::from(&copy));
    });
}

#[test]
fn needs_a_pointer_buffer_as_large_as_the_real_one() {
    static SERVER: ServerManager<1, 1, 0x10> = ServerManager::new();

    with_session(|_, _| {
        let (port, client) = create_port(1, false, None).unwrap();
        SERVER.register_mitm(port, accept);
        // The only place for a session is free again after the first client.
        for _ in 0..2 {
            let session = connect_to_port(client.raw()).unwrap();
            let signaled = SERVER.wait_signaled().unwrap();
            let result = SERVER.process(signaled).map(|_| ());
            assert_eq!(result, Err(sf::hipc::POINTER_BUFFER_TOO_SMALL));
            let session = Session::new(session).map(|_| ());
            assert_eq!(session, Err(svc::SESSION_CLOSED));
        }
    });
}

/// The IDs of the objects must be the same in both domains.
#[test]
fn keeps_domains_in_step() {
    with_session(|_, session| {
        let domain = session.into_domain().unwrap();
        let client = ExampleClient::from(domain.root());
        check_commands(&client);

        let real = client.counter(0).unwrap().1.unwrap();
        let fast = client.counter(10).unwrap().1.unwrap();
        let id = |counter: &CounterClient<DomainObject<'_>>| counter.connection().object_id();
        assert_ne!(id(&real), id(&fast));
        assert_eq!((real.add(1), fast.add(1)), (Ok(1), Ok(12)));
        // The real service knows the replaced object under the same ID.
        assert_eq!(client.read_counter(id(&fast).unwrap(), 100), Ok(112));

        // An object can get a session of its own, on both sides or only in the real service.
        let copy = domain.copy_object(id(&fast).unwrap()).unwrap();
        assert_eq!(CounterClient::from(copy).add(1), Ok(14));
        let copy = domain.copy_object(id(&real).unwrap()).unwrap();
        assert_eq!(CounterClient::from(copy).add(1), Ok(2));
        let copy = domain.copy_object(client.connection().object_id().unwrap());
        check_commands(&ExampleClient::from(copy.unwrap()));
        assert!(domain.copy_object(ObjectId(77)).is_err());

        assert_eq!(COUNTERS.len(), 2);
        let old = id(&real);
        drop(real);
        assert_eq!(COUNTERS.len(), 1);
        drop(fast);
        ams_svc_user::sleep_thread(1);
        assert_eq!(COUNTERS.len(), 0);
        let real = client.counter(0).unwrap().1.unwrap();
        let fast = client.counter(1).unwrap().1.unwrap();
        assert!(id(&real) == old || id(&fast) == old);
    });
}
