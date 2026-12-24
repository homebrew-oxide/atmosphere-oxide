// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Compares the requests with the ones of `nx-sf`, whose tests have the bytes of libnx. The
//! server gets the requests of `nx-sf`, which reads the replies.

mod common;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::AtomicU32;

use ams_os::Mutex;
use ams_results::{Error, fs, svc};
use ams_sf::*;
use ams_svc::Handle;
use ams_svc::ipc::{MessageBuffer, MessageLayout};
use ams_svc_user::{
    OwnedHandle, create_event, create_session, reply_and_receive, send_sync_request, simulation,
    with_thread_local_region,
};
use bytemuck::{Pod, Zeroable};
use nx_sf::{Buffer, Closing, RawHandle, Reply, ResultCode, Service, Transport, cmif};

use common::*;

type Words = [u32; 0x40];

/// Sends the requests of `nx-sf` to the simulation, and keeps the last one.
#[derive(Clone)]
struct Wire(Rc<Cell<Words>>);

impl Wire {
    fn new() -> Self {
        Self(Rc::new(Cell::new([0; 0x40])))
    }

    fn service(&self, session: Handle) -> Service<Self> {
        // SAFETY: The values in the requests of these tests are not addresses.
        unsafe { Service::borrowed(self.clone(), RawHandle(session.0)) }
    }

    /// Lets `send` write a request without a server, and compares it with the last one of `nx-sf`.
    #[track_caller]
    fn compare<R>(&self, send: impl FnOnce() -> R) -> R {
        // What was in the buffer before must not get into the request.
        with_thread_local_region(|region| region.message_buffer().write(0, &[0xAAAA_AAAA; 0x40]));
        let result = send();
        let mut actual = [0; 0x40];
        with_thread_local_region(|region| region.message_buffer().read(0, &mut actual));

        let expected = self.0.get();
        let atomics = expected.map(AtomicU32::new);
        let message = MessageBuffer::new(&atomics);
        let header = message.header();
        let length = MessageLayout::new(header, message.special_header(header)).words();
        assert_eq!(actual[..length], expected[..length]);
        result
    }
}

impl Transport for Wire {
    unsafe fn send(
        &self,
        session: RawHandle,
        request: &nx_sf::MessageBuffer<'_>,
    ) -> Result<Reply, ResultCode> {
        let mut words: Words = bytemuck::cast(*request.as_bytes());
        self.0.set(words);
        with_thread_local_region(|region| {
            let message = region.message_buffer();
            message.write(0, &words);
            // SAFETY: The request borrows the memory of its descriptors.
            unsafe { send_sync_request(Handle(session.0)) }
                .map_err(|error| ResultCode::from_raw(error.raw()))?;
            message.read(0, &mut words);
            Ok(Reply::new(bytemuck::cast(words)))
        })
    }

    fn close(&self, handle: Closing<Self>) {
        // SAFETY: The handle comes from a reply, and its owner gave it up.
        drop(unsafe { OwnedHandle::from_raw(Handle(handle.raw().0)) });
    }

    fn wait_on(&self, _word: &AtomicU32, _expected: u32) {
        panic!("only one thread uses this");
    }

    fn wake_all(&self, _word: &AtomicU32) {}
}

/// A connection without a session. The request stays in the message buffer.
struct Nowhere {
    object: Option<ObjectId>,
    pointer_buffer_size: u16,
}

impl Connection for Nowhere {
    type Object = Self;

    fn session(&self) -> Handle {
        Handle::INVALID
    }

    fn object_id(&self) -> Option<ObjectId> {
        self.object
    }

    fn pointer_buffer_size(&self) -> u16 {
        self.pointer_buffer_size
    }

    fn object(&self, _object: client::NewObject) -> Option<Self> {
        None
    }
}

/// Compares the last request with a command of the same object.
#[track_caller]
fn compare<R>(service: &Service<Wire>, command: impl FnOnce(ExampleClient<&Nowhere>) -> Result<R>) {
    let connection = Nowhere {
        object: (service.object_id() != 0).then(|| ObjectId(service.object_id())),
        pointer_buffer_size: service.pointer_buffer_size(),
    };
    let result = service
        .transport()
        .compare(|| command((&connection).into()));
    assert_eq!(result.map(drop), Err(svc::INVALID_HANDLE));
}

fn code<T>(error: Error) -> Result<T, ResultCode> {
    Err(ResultCode::from_raw(error.raw()))
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Values {
    a: u8,
    c: u8,
    f: u16,
    d: u32,
    b: u64,
    e: Range,
}

fn check_example(service: &Service<Wire>) {
    let e = Range { offset: 5, size: 6 };
    let values = Values {
        a: 1,
        c: 1,
        f: 7,
        d: 4,
        b: 2,
        e,
    };
    let reply: [u64; 4] = service.request(0).input(&values).send_out().unwrap();
    compare(service, |it| it.values(1, 2, true, 4, e, 7));
    assert_eq!(reply, [8 << 16, 5, 6, 18]);

    let reply = service.request(1).send();
    compare(service, |it| it.fail());
    assert_eq!(reply, code(fs::SD_CARD_NOT_PRESENT));

    let reply = service.request(2).send_pid().input(&[3_u64, 0]).send_out();
    compare(service, |it| it.client(SendProcessId, 3));
    assert_eq!(reply, Ok([4, PROCESS_ID]));

    let id = AppletResourceUserId(PROCESS_ID);
    let reply = service.request(3).send_pid().input(&id.0).send_out();
    compare(service, |it| it.applet(id));
    assert_eq!(reply, Ok(PROCESS_ID));

    for size in [0, 1, 0x30, 0x300, 0x900] {
        let input: Vec<u8> = (0..size).map(|index| index as u8 ^ 0x5A).collect();
        let output = &mut *vec![0; size];
        let reversed: Vec<u8> = input.iter().rev().copied().collect();

        let buffers = (Buffer::map_in(&input), Buffer::map_out(output));
        let request = service.request(4).buffer(buffers.0).buffer(buffers.1);
        assert_eq!(request.send_out(), Ok(size as u64));
        compare(service, |it| it.reverse(&input, output));
        assert_eq!(output, reversed);

        output.fill(0);
        let buffers = (Buffer::auto_in(&input), Buffer::auto_out(output));
        let request = service.request(6).buffer(buffers.0).buffer(buffers.1);
        assert_eq!(request.input(&0_u8).send_out(), Ok(size as u64));
        compare(service, |it| it.reverse_auto(&input, 0, output));
        assert_eq!(output, reversed);

        if size < 0x400 {
            output.fill(0);
            let buffers = (Buffer::pointer_in(&input), Buffer::pointer_out(output));
            let request = service.request(5).buffer(buffers.0).buffer(buffers.1);
            assert_eq!(request.send_out(), Ok(size as u64));
            compare(service, |it| it.reverse_pointer(&input, output));
            assert_eq!(output, reversed);
        }
    }

    let (input, output) = ([9_u8], &mut [0; 0x20]);
    let request = service
        .request(7)
        .buffer(Buffer::map_in(&input).non_secure());
    let reply = request.buffer(Buffer::map_out(output).non_device()).send();
    compare(service, |it| it.attributes(&input, output));
    assert_eq!((reply, *output), (Ok(()), [9; 0x20]));

    let (input, output) = ([1_u32, 2, 3], &mut [0_u16; 3]);
    let request = service.request(8).buffer(Buffer::map_in(&input));
    let reply = request.buffer(Buffer::pointer_out(output)).send_out();
    compare(service, |it| it.sum(&input, output));
    assert_eq!((reply, *output), (Ok(6_u32), [1, 2, 3]));

    let path = Path::new("/a/b");
    let output = &mut Path::new("");
    let request = service.request(9).buffer(Buffer::pointer_in(&path.0));
    let reply = request
        .buffer(Buffer::fixed_pointer_out(&mut output.0))
        .send_out();
    compare(service, |it| it.path(&path, output));
    assert_eq!((reply, *output), (Ok(4_u32), Path::new("/A/B")));
}

fn check_handles_and_objects(service: &Service<Wire>) {
    let (first, second) = create_event().unwrap();
    let request = service.request(10).handle(RawHandle(first.raw().0));
    let request = request.handle(RawHandle(second.raw().0));
    let reply = request.input(&3_u32).send_out();
    compare(service, |it| it.take_handles(first.raw(), second.raw(), 3));
    assert_eq!(reply, Ok([0x0101_u32, 3]));

    let handle = service.request(11).input(&0_u8).send_copy_handle().unwrap();
    compare(service, |it| it.copy_handle(false));
    assert!(handle.raw().is_valid());

    let mut reply = service.request(12).transact::<u64>().unwrap();
    compare(service, |it| it.move_handle());
    assert!(reply.data == 7 && reply.move_handle().unwrap().raw().is_valid());

    // The value has two bytes, but the ID of an object always comes after a whole word.
    let request = service.request(13).input(&40_u32);
    let mut reply = request.transact::<u32>().unwrap();
    compare(service, |it| it.counter(40));
    assert_eq!(reply.data, 3);
    let counter = reply.object().unwrap();
    assert_eq!(counter.request(0).input(&2_u32).send_out(), Ok(42_u32));

    let mut reply = service.request(14).transact::<[u8; 0]>().unwrap();
    compare(service, |it| it.no_counter());
    assert!(reply.optional_object().is_none());

    let thread = ams_os::thread::current();
    thread.set_ipc_inline_context(0x0102_0304);
    let reply = service.request(17).context(0x0102_0304).send_out();
    compare(service, |it| it.context());
    thread.set_ipc_inline_context(0);
    assert_eq!(reply, Ok(0x0102_0304_u32));

    if service.object_id() != 0 {
        let request = service.request(15).object(&counter).input(&100_u64);
        assert_eq!(request.send_out(), Ok(142_u64));
        let id = ObjectId(counter.object_id());
        compare(service, |it| it.read_counter(id, 100));

        let output = &mut [0; 3];
        let request = service.request(19).object(&counter).object(&counter);
        let request = request.buffer(Buffer::pointer_out(output)).input(&9_u8);
        assert_eq!(request.send_out(), Ok(84_u32));
        compare(service, |it| it.add_counters(9, id, id, output));
        assert_eq!(*output, [9; 3]);
    }
}

#[test]
fn sends_the_same_requests_as_libnx() {
    simulation::run(|| {
        let fixture = Fixture::new(1);
        let session = fixture.server.connect(example()).unwrap();
        let service = Wire::new().service(session.raw());
        assert_eq!(service.pointer_buffer_size(), 0x800);
        check_example(&service);
        check_handles_and_objects(&service);

        let domain = service.into_domain().unwrap();
        check_example(&domain);
        check_handles_and_objects(&domain);
        drop((domain, session));
        fixture.stop();
    });
}

/// Returns the reply to a control request that asks for a number.
const fn control_reply(value: u32) -> Words {
    let mut words = [0; 0x40];
    words[1] = 12;
    words[4] = u32::from_le_bytes(*b"SFCO");
    words[8] = value;
    words
}

/// The reply to a session that becomes a domain, with the ID 1 for its object.
const CONVERTED: Words = control_reply(1);

/// Returns the request that `send` sends to its session after `replies` others.
fn record(replies: usize, send: impl FnOnce(OwnedHandle)) -> Words {
    static REQUEST: Mutex<Words> = Mutex::new([0; 0x40]);
    let (server, client) = create_session(false, 0).unwrap();
    let thread = spawn("recorder", move || {
        let mut target = Handle::INVALID;
        for _ in 0..=replies {
            with_thread_local_region(|region| {
                let message = region.message_buffer();
                if target != Handle::INVALID {
                    message.write(0, &CONVERTED);
                    // SAFETY: The reply has no descriptors.
                    let (result, _) = unsafe { reply_and_receive(&[], target, 0) };
                    assert_eq!(result, Err(svc::TIMED_OUT));
                }
                message.write(0, &[0; 0x40]);
                // SAFETY: The empty message has no descriptors.
                let (result, _) =
                    unsafe { reply_and_receive(&[server.raw()], Handle::INVALID, -1) };
                result.unwrap();
                message.read(0, &mut *REQUEST.lock());
            });
            target = server.raw();
        }
    });
    send(client);
    thread.join();
    *REQUEST.lock()
}

/// The requests that every session and every domain understands.
#[test]
fn sends_the_same_requests_to_the_server_itself() {
    simulation::run(|| {
        let wire = Wire::new();
        let sent_to = |send: fn(&Wire, RawHandle)| {
            send(&wire, RawHandle::INVALID);
            wire.0.get()
        };

        let expected =
            sent_to(|wire, it| assert!(cmif::query_pointer_buffer_size(wire, it).is_err()));
        let actual = record(0, |it| assert!(Session::new(it).is_err()));
        assert_eq!(actual, expected);

        let expected = sent_to(|wire, it| assert!(cmif::clone_current_object(wire, it).is_err()));
        let actual = record(0, |it| {
            let session = Session::without_pointer_buffer(it);
            assert!(session.try_clone().is_err());
        });
        assert_eq!(actual, expected);

        let expected =
            sent_to(|wire, it| assert!(cmif::convert_current_object_to_domain(wire, it).is_err()));
        let actual = record(0, |it| {
            assert!(Session::without_pointer_buffer(it).into_domain().is_err());
        });
        assert_eq!(actual, expected);

        let actual = record(0, |it| drop(Session::without_pointer_buffer(it)));
        assert_eq!(actual[..2], [2, 0]);
        let actual = record(0, |it| drop(TipcSession::new(it)));
        assert_eq!(actual[..2], [15, 0]);

        let copy = |wire: &Wire, it| cmif::copy_from_current_domain(wire, it, 5);
        assert!(copy(&wire, RawHandle::INVALID).is_err());
        let actual = record(1, |it| {
            let domain = Session::without_pointer_buffer(it).into_domain().unwrap();
            assert!(domain.copy_object(ObjectId(5)).is_err());
        });
        assert_eq!(actual, wire.0.get());

        let fixture = Fixture::new(1);
        let session = fixture.server.connect(example()).unwrap();
        let service = wire.service(session.raw());
        let service = service.into_domain().unwrap();
        let counter = service.request(13).input(&1_u32).send_object().unwrap();
        let id = ObjectId(counter.object_id());
        drop(counter);
        let expected = wire.0.get();
        let actual = record(1, |it| {
            let domain = Session::without_pointer_buffer(it).into_domain().unwrap();
            assert!(domain.close_object(id).is_err());
        });
        assert_eq!(actual, expected);
        drop((service, session));
        fixture.stop();
    });
}

tipc_interface! {
    trait ISmall => SmallClient {
        [0] fn values(&self, a: u64, b: u32, c: bool) -> Result<(u32, bool)>;
        [1] fn copy(&self, a: u32, input: InBuffer<'_>, output: OutBuffer<'_>) -> Result<u32>;
        [2] fn take(&self, client: ClientProcessId, handle: CopyHandle) -> Result<bool>;
        [65000] fn give(&self) -> Result<OutMoveHandle>;
        [65001] fn fail(&self);
    }
}

struct Small;

impl ISmall for Small {
    fn values(&self, a: u64, b: u32, c: bool) -> Result<(u32, bool)> {
        Ok((a as u32 + b, !c))
    }

    fn copy(&self, a: u32, input: InBuffer<'_>, mut output: OutBuffer<'_>) -> Result<u32> {
        let mut bytes = vec![0; input.len()];
        input.copy_to(&mut bytes);
        Ok(output.copy_from(&bytes) as u32 + a)
    }

    fn take(&self, client: ClientProcessId, handle: CopyHandle) -> Result<bool> {
        Ok(client.0 == PROCESS_ID && handle.0.is_some())
    }

    fn give(&self) -> Result<OutMoveHandle> {
        Ok(create_event()?.0.into())
    }

    fn fail(&self) {}
}

#[test]
fn sends_the_same_requests_as_libnx_for_tipc() {
    simulation::run(|| {
        // As a client of CMIF, `nx-sf` first asks for the size of the pointer buffer.
        let server = shared(TipcServer::<1, 1>::with_fallback(|_, message| {
            message.write(0, &control_reply(0));
            Ok(None)
        }));
        let object = Object::<dyn ISmall>::from_static(&Small);
        let session = server.connect(object).unwrap();
        let thread = spawn("server", || server.run(0));
        let wire = Wire::new();
        let service = wire.service(session.raw());
        let request = |command| service.tipc_request(command);
        let nowhere = Nowhere {
            object: None,
            pointer_buffer_size: 0,
        };
        let client = SmallClient::from(&nowhere);
        let failed = Err(svc::INVALID_HANDLE);

        let reply = request(0).input(&[1_u32, 0, 2, 1]).send_out();
        let result = wire.compare(|| client.values(1, 2, true));
        assert_eq!((reply, result.map(drop)), (Ok([3_u32, 0]), failed));

        let input = [1_u8, 2, 3, 4, 5];
        let output = &mut [0; 5];
        let buffers = (Buffer::map_in(&input), Buffer::map_out(output));
        let request_with_buffers = request(1).buffer(buffers.0).buffer(buffers.1);
        let reply = request_with_buffers.input(&9_u32).send_out();
        let result = wire.compare(|| client.copy(9, &input, output));
        assert_eq!((reply, result.map(drop)), (Ok(14_u32), failed));
        assert_eq!(*output, input);

        let (event, _) = create_event().unwrap();
        let handle = RawHandle(event.raw().0);
        let reply = request(2).send_pid().handle(handle).send_out();
        let result = wire.compare(|| client.take(SendProcessId, event.raw()));
        assert_eq!((reply, result.map(drop)), (Ok(1_u32), failed));

        let handle = request(65000).send_move_handle().unwrap();
        let result = wire.compare(|| client.give());
        assert_eq!((handle.raw().is_valid(), result.map(drop)), (true, failed));

        let reply = request(65001).send();
        let result = wire.compare(|| client.fail());
        assert_eq!((reply, result), (Ok(()), failed));

        drop(session);
        server.request_stop();
        thread.join();
    });
}
