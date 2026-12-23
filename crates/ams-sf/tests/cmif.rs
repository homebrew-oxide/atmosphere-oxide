// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use ams_os::Mutex;
use ams_results::{fs, svc};
use ams_sf::*;
use ams_svc::Handle;
use ams_svc_user::simulation;

use common::derived::DerivedClient;
use common::*;

#[test]
fn passes_values() {
    with_client(|_, client| {
        let range = Range {
            offset: 0x1000,
            size: 0x20,
        };
        let result = client.values(1, 2 << 40, true, 3, range, 0xFFF);
        assert_eq!(result, Ok((false, range, 0x1000, (2 << 40) + 0x1024)));
        assert_eq!(client.fail(), Err(fs::SD_CARD_NOT_PRESENT));
        // The session still works after an error.
        assert_eq!(client.context(), Ok(0));
    });
}

#[test]
fn knows_the_client() {
    with_client(|_, client| {
        assert_eq!(client.client(SendProcessId, 5), Ok((PROCESS_ID, 6)));
        assert_eq!(client.applet(AppletResourceUserId(0)), Ok(0));
        assert_eq!(
            client.applet(AppletResourceUserId(PROCESS_ID)),
            Ok(PROCESS_ID)
        );
        let other = client.applet(AppletResourceUserId(PROCESS_ID + 1));
        assert_eq!(other, Err(svc::SESSION_CLOSED));
    });
}

#[test]
fn passes_buffers() {
    with_client(|_, client| {
        let input: Vec<u8> = (0..=255).collect();
        let reversed: Vec<u8> = (0..=255).rev().collect();
        let mut output = [0; 0x100];

        assert_eq!(client.reverse(&input, &mut output), Ok(0x100));
        assert_eq!(output[..], reversed[..]);
        assert_eq!(client.reverse(&[], &mut []), Ok(0));

        output.fill(0);
        assert_eq!(client.reverse_pointer(&input, &mut output), Ok(0x100));
        assert_eq!(output[..], reversed[..]);
        assert_eq!(client.reverse_pointer(&[], &mut []), Ok(0));

        client.attributes(&[7], &mut output).unwrap();
        assert_eq!(output, [7; 0x100]);

        let mut low = [0; 3];
        assert_eq!(client.sum(&[0x1_0001, 2, 3], &mut low), Ok(0x1_0006));
        assert_eq!(low, [1, 2, 3]);

        let mut path = Path::new("");
        assert_eq!(client.path(&Path::new("/save/file"), &mut path), Ok(10));
        assert_eq!(path, Path::new("/SAVE/FILE"));
    });
}

#[test]
fn chooses_between_pointers_and_mapping() {
    with_client(|_, client| {
        // Both fit the pointer buffer, only one of them, or none.
        for (input, output) in [
            (0x100, 0x100),
            (0x700, 0x200),
            (0x900, 0x80),
            (0x2000, 0x3000),
        ] {
            let input: Vec<u8> = (0..input).map(|index| index as u8).collect();
            let mut output = vec![0; output];
            let size = input.len().min(output.len());
            assert_eq!(
                client.reverse_auto(&input, 0xFF, &mut output),
                Ok(size as u64)
            );
            let expected = input.iter().rev().map(|byte| byte ^ 0xFF).take(size);
            assert!(output[..size].iter().copied().eq(expected));
        }
    });
}

#[test]
fn passes_handles() {
    with_client(|_, client| {
        let before = simulation::open_handles();
        let (writable, readable) = ams_svc_user::create_event().unwrap();
        let result = client.take_handles(writable.raw(), readable.raw(), 9);
        assert_eq!(result, Ok((9, true, true)));
        let invalid = client.take_handles(Handle::INVALID, writable.raw(), 9);
        assert_eq!(invalid, Ok((9, false, true)));
        drop((writable, readable));

        drop(client.copy_handle(true).unwrap().unwrap());
        drop(client.copy_handle(false).unwrap().unwrap());
        let (handle, value) = client.move_handle().unwrap();
        assert!(handle.is_some());
        assert_eq!(value, 7);
        drop(handle);
        assert_eq!(simulation::open_handles(), before);
    });
}

#[test]
fn returns_objects() {
    with_client(|fixture, client| {
        let before = simulation::open_handles();
        let (value, counter) = client.counter(10).unwrap();
        assert_eq!(value, 3);
        let counter: CounterClient<Session> = counter.unwrap();
        assert_eq!(counter.add(5), Ok(15));
        let copy = CounterClient::from(counter.connection().try_clone().unwrap());
        copy.reset().unwrap();
        assert_eq!(counter.add(1), Ok(1));
        drop((copy, counter));
        assert_eq!(simulation::open_handles(), before);

        assert!(client.no_counter().unwrap().is_none());
        // Objects are only an argument in a domain.
        assert_eq!(
            client.read_counter(ObjectId(1), 0),
            Err(svc::SESSION_CLOSED)
        );
        assert_eq!(client.fail(), Err(svc::SESSION_CLOSED));
        // Other sessions are not affected.
        let session = fixture.connect(example());
        assert_eq!(ExampleClient::from(&session).context(), Ok(0));
    });
}

#[test]
fn serves_domains() {
    simulation::run(|| {
        let fixture = Fixture::new(1);
        let domain = fixture.connect(example()).into_domain().unwrap();
        let client = ExampleClient::from(domain.root());
        let before = simulation::open_handles();
        let (_, counter) = client.counter(20).unwrap();
        let counter = counter.unwrap();
        assert_eq!(counter.add(1), Ok(21));
        assert_eq!(simulation::open_handles(), before);

        let id = counter.connection().object_id().unwrap();
        assert_eq!(client.read_counter(id, 100), Ok(121));
        let mut output = [0; 4];
        assert_eq!(client.reverse_auto(&[1, 2, 3, 4], 0, &mut output), Ok(4));
        assert_eq!(output, [4, 3, 2, 1]);
        assert_eq!(client.fail(), Err(fs::SD_CARD_NOT_PRESENT));
        assert!(client.no_counter().unwrap().is_none());

        // The object goes away in the server, and its ID is free again.
        let count = COUNTERS.len();
        drop(counter);
        assert_eq!(COUNTERS.len(), count - 1);
        let (_, counter) = client.counter(0).unwrap();
        assert_eq!(counter.unwrap().connection().object_id(), Some(id));

        // An ID of the wrong interface closes the session, and with it everything in the domain.
        let root = client.connection().object_id().unwrap();
        assert_eq!(client.read_counter(root, 0), Err(svc::SESSION_CLOSED));
        drop(client);
        drop(domain);
        fixture.stop();
    });
}

/// A program can keep the ID of an object without a reference to the domain.
#[test]
fn closes_an_object_by_its_id() {
    simulation::run(|| {
        let fixture = Fixture::new(1);
        let domain = fixture.connect(example()).into_domain().unwrap();
        let client = ExampleClient::from(domain.root());
        let (_, counter) = client.counter(5).unwrap();
        let counter = std::mem::ManuallyDrop::new(counter.unwrap());
        let id = counter.connection().object_id().unwrap();
        assert_eq!(client.read_counter(id, 1), Ok(6));
        let count = COUNTERS.len();
        assert_eq!(domain.close_object(id), Ok(()));
        assert_eq!(COUNTERS.len(), count - 1);
        // The server does not say that the ID is not there any more.
        assert_eq!(domain.close_object(id), Ok(()));
        assert_eq!(client.fail(), Err(fs::SD_CARD_NOT_PRESENT));
        drop(client);
        drop(domain);
        fixture.stop();
    });
}

#[test]
fn includes_the_commands_of_a_base() {
    simulation::run(|| {
        let fixture = Fixture::new(1);
        let object: Object<dyn derived::IDerived> =
            Object::from_static(shared(Counter(Mutex::new(4))));
        let session = fixture.connect(object);
        let client = DerivedClient::from(&session);
        assert_eq!(client.twice(), Ok(8));
        assert_eq!(client.base().add(1), Ok(5));
        assert_eq!(client.twice(), Ok(10));
        drop(session);
        fixture.stop();
    });
}

#[test]
fn passes_the_context_on() {
    with_client(|_, client| {
        let thread = ams_os::thread::current();
        thread.set_ipc_inline_context(0x0102_0304);
        assert_eq!(client.context(), Ok(0x0102_0304));
        assert_eq!(client.client(SendProcessId, 1), Ok((PROCESS_ID, 2)));
        thread.set_ipc_inline_context(0);
        assert_eq!(client.context(), Ok(0));
    });
}
