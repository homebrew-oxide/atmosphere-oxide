// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Requests that a client cut off or damaged. They must never harm the server.

mod common;

use std::sync::atomic::{AtomicU32, Ordering};

use ams_os::Mutex;
use ams_os::thread::JoinHandle;
use ams_results::{Error, svc};
use ams_sf::*;
use ams_svc::Handle;
use ams_svc::ipc::{
    Descriptor, MapAliasDescriptor, MessageBuffer, MessageCounts, MessageHeader, MessageLayout,
    PointerDescriptor, ReceiveListCountType, ReceiveListEntry, SpecialHeader,
};
use ams_svc_user::{
    OwnedHandle, create_event, create_session, descriptor_address, reply_and_receive,
    send_sync_request, simulation, with_thread_local_region,
};
use ams_util::TinyMt;

use common::mitm::MitmFixture;
use common::*;

const WORDS: usize = 0x40;
/// The size of the memory that every damaged descriptor refers to.
const MEMORY: usize = 0x1000;

type Words = [u32; WORDS];

/// A connection whose requests nobody answers, to get their bytes.
struct Recorder<'a> {
    session: &'a OwnedHandle,
    object: Option<ObjectId>,
}

impl Connection for Recorder<'_> {
    type Object = Self;

    fn session(&self) -> Handle {
        self.session.raw()
    }

    fn object_id(&self) -> Option<ObjectId> {
        self.object
    }

    fn pointer_buffer_size(&self) -> u16 {
        0x800
    }

    fn object(&self, _object: client::NewObject) -> Option<Self> {
        None
    }
}

/// Returns the request that `send` sends.
fn record(object: Option<ObjectId>, send: impl FnOnce(Recorder<'_>)) -> Words {
    static WORDS_OF_REQUEST: Mutex<Words> = Mutex::new([0; WORDS]);
    let (server, client) = create_session(false, 0).unwrap();
    let thread = spawn("recorder", move || {
        let memory = shared([0_u8; MEMORY]);
        with_thread_local_region(|region| {
            let message = region.message_buffer();
            let counts = MessageCounts {
                receive_list: ReceiveListCountType::TO_SINGLE_BUFFER,
                ..MessageCounts::default()
            };
            let header = MessageHeader::new(0, false, counts);
            message.set_header(header);
            let list = MessageLayout::new(header, SpecialHeader::NONE).receive_list();
            message.set(
                list,
                ReceiveListEntry::new(descriptor_address(memory), MEMORY),
            );
            // SAFETY: Nothing else uses the memory, which is never freed.
            let (result, _) = unsafe { reply_and_receive(&[server.raw()], Handle::INVALID, -1) };
            result.unwrap();
            // The receive list stays with the client, so this one is new.
            let (header, _, layout) = layout(message).unwrap();
            for index in 0..header.receive_list_count().entries() {
                let index = layout.receive_list() + index * ReceiveListEntry::WORDS;
                message.set(index, ReceiveListEntry::new(0, MEMORY));
            }
            message.read(0, &mut *WORDS_OF_REQUEST.lock());
        });
    });
    send(Recorder {
        session: &client,
        object,
    });
    thread.join();
    *WORDS_OF_REQUEST.lock()
}

/// Returns the headers of a message that the kernel accepts, as far as its size goes.
fn layout(message: MessageBuffer<'_>) -> Option<(MessageHeader, SpecialHeader, MessageLayout)> {
    let header = message.header();
    let special = message.special_header(header);
    let layout = MessageLayout::new(header, special);
    // The receive list can come before the end of the data.
    let words = layout.words().max(layout.raw_data() + header.raw_count());
    (words <= WORDS).then_some((header, special, layout))
}

/// Makes the descriptors refer to memory that exists, which is what the real kernel checks.
fn repair(
    message: MessageBuffer<'_>,
    random: &mut TinyMt,
    memory: &Mutex<[u8; MEMORY]>,
    handle: Handle,
) {
    let Some((header, special, layout)) = layout(message) else {
        return;
    };
    let address = descriptor_address(&raw const *memory.lock());
    let handles = layout.special_data() + usize::from(special.has_process_id()) * 2;
    for index in handles..layout.pointer_descriptors() {
        if !random.next_u32().is_multiple_of(4) {
            message.set_handle(index, handle);
        }
    }
    for index in 0..header.pointer_count() {
        let index = layout.pointer_descriptors() + index * PointerDescriptor::WORDS;
        let old: PointerDescriptor = message.get(index);
        let new = PointerDescriptor::new(address, old.size().min(MEMORY), old.index());
        message.set(index, new);
    }
    for index in 0..header.map_alias_count() {
        let index = layout.map_alias_descriptors() + index * MapAliasDescriptor::WORDS;
        let old: MapAliasDescriptor = message.get(index);
        let size = old.size().min(MEMORY as u64);
        message.set(
            index,
            MapAliasDescriptor::new(address, size, old.attribute()),
        );
    }
    // The kernel refuses to use a list that overlaps the rest. Entries would damage descriptors.
    if layout.receive_list() < layout.raw_data() + header.raw_count() {
        return;
    }
    for index in 0..header.receive_list_count().entries() {
        let index = layout.receive_list() + index * ReceiveListEntry::WORDS;
        let old: ReceiveListEntry = message.get(index);
        message.set(
            index,
            ReceiveListEntry::new(address, old.size().min(MEMORY)),
        );
    }
}

fn damage(words: &mut Words, random: &mut TinyMt) {
    const VALUES: [u32; 6] = [0, 1, 0x7F, 0x7FFF_FFFF, 0x8000_0000, u32::MAX];
    let mut below = |limit: usize| random.next_u32() as usize % limit;
    for _ in 0..=below(3) {
        match below(6) {
            0 => words[below(0x20)] ^= 1 << below(32),
            1 => words[below(0x20)] = VALUES[below(VALUES.len())],
            // The number of words, of descriptors, and of handles.
            2 => words[1] = words[1] & !0x3FF | below(0x20) as u32,
            3 => words[0] ^= 1 << (16 + below(16)),
            4 => words[2] ^= 1 << below(9),
            // A byte somewhere, which often is a small number.
            _ => {
                let shift = below(4) * 8;
                let word = &mut words[below(0x20)];
                *word = *word & !(0xFF << shift) | (below(0x20) as u32) << shift;
            }
        }
    }
}

/// Sends a request and returns the result of the kernel. Closes all handles in the reply.
fn send(session: &OwnedHandle, prepare: impl FnOnce(MessageBuffer<'_>)) -> Result {
    with_thread_local_region(|region| {
        let message = region.message_buffer();
        prepare(message);
        // SAFETY: `prepare` calls `repair`, or keeps the descriptors out of the message.
        unsafe { send_sync_request(session.raw()) }?;
        let (_, special, layout) = layout(message).expect("the kernel checks replies");
        assert!(!special.has_process_id());
        for index in layout.special_data()..layout.pointer_descriptors() {
            // SAFETY: The kernel put the handle into the reply, and nothing else has it.
            drop(unsafe { OwnedHandle::from_raw(message.handle(index)) });
        }
        Ok(())
    })
}

/// Sends damaged versions of the requests and returns how many got a reply.
fn send_damaged(
    seed: u32,
    count: usize,
    requests: &[Words],
    connect: impl Fn() -> (OwnedHandle, Option<u32>),
) -> usize {
    let mut random = TinyMt::from_seed(seed);
    let memory = shared(Mutex::new([0x55; MEMORY]));
    let (event, _) = create_event().unwrap();
    let mut session = connect();
    let mut replies = 0;
    for index in 0..count {
        let mut words = requests[index % requests.len()];
        if let Some(object) = session.1 {
            set_object(&mut words, object);
        }
        damage(&mut words, &mut random);
        let result = send(&session.0, |message| {
            message.write(0, &words);
            repair(message, &mut random, memory, event.raw());
        });
        match result {
            Ok(()) => replies += 1,
            Err(svc::SESSION_CLOSED) => session = connect(),
            // The kernel did not like it, or the reply did not fit.
            Err(_) => {}
        }
    }
    replies
}

/// Changes the target of a request to a domain.
fn set_object(words: &mut Words, id: u32) {
    let message = words.map(AtomicU32::new);
    let (_, _, layout) = layout(MessageBuffer::new(&message)).unwrap();
    words[layout.raw_data().next_multiple_of(4) + 1] = id;
}

/// Returns a request for every command of [`IExample`].
fn example_requests(object: Option<ObjectId>) -> Vec<Words> {
    type Send = fn(ExampleClient<Recorder<'_>>);
    let (event, _) = create_event().unwrap();
    static EVENT: AtomicU32 = AtomicU32::new(0);
    EVENT.store(event.raw().0, Ordering::Relaxed);
    let commands: &[Send] = &[
        |it| {
            let range = Range { offset: 1, size: 2 };
            assert!(it.values(1, 2, true, 3, range, 4).is_err());
        },
        |it| assert!(it.fail().is_err()),
        |it| assert!(it.client(SendProcessId, 1).is_err()),
        |it| assert!(it.applet(AppletResourceUserId(PROCESS_ID)).is_err()),
        |it| assert!(it.reverse(&[1; 0x30], &mut [0; 0x40]).is_err()),
        |it| assert!(it.reverse_pointer(&[1; 0x30], &mut [0; 0x40]).is_err()),
        |it| assert!(it.reverse_auto(&[1; 0x30], 1, &mut [0; 0x40]).is_err()),
        |it| assert!(it.reverse_auto(&[1; 0x900], 1, &mut [0; 0x900]).is_err()),
        |it| assert!(it.attributes(&[1; 0x30], &mut [0; 0x40]).is_err()),
        |it| assert!(it.sum(&[1; 0x30], &mut [0; 0x40]).is_err()),
        |it| assert!(it.path(&Path::new("/a"), &mut Path::new("")).is_err()),
        |it| {
            let event = Handle(EVENT.load(Ordering::Relaxed));
            assert!(it.take_handles(event, event, 1).is_err());
        },
        |it| assert!(it.copy_handle(false).is_err()),
        |it| assert!(it.move_handle().is_err()),
        |it| assert!(it.counter(1).is_err()),
        |it| assert!(it.no_counter().is_err()),
        |it| assert!(it.context().is_err()),
        |it| assert!(it.defer(0).is_err()),
    ];
    let requests = commands
        .iter()
        .map(|send| record(object, |it| send(it.into())));
    let mut requests: Vec<_> = requests.collect();
    if object.is_some() {
        requests.push(record(object, |it| {
            assert!(
                ExampleClient::from(it)
                    .read_counter(ObjectId(1), 1)
                    .is_err()
            );
        }));
    }
    requests
}

/// Starts a server that gives up on deferred requests.
fn start() -> (&'static Server, JoinHandle) {
    let server: &'static Server = shared(Server::new());
    let thread = spawn("server", || {
        while let Some(signaled) = server.wait_signaled() {
            if let Some(request) = server.process(signaled).unwrap() {
                server.abandon(request);
            }
        }
    });
    (server, thread)
}

fn check_example(seed: u32, object: Option<ObjectId>) {
    simulation::run(|| {
        let requests = example_requests(object);
        let (server, thread) = start();
        let example = example();
        let connect = || {
            let session = server.connect(example.clone()).unwrap();
            let id = object.map(|_| convert_to_domain(&session));
            (session, id)
        };
        let before = simulation::open_handles();
        let replies = send_damaged(seed, 4000, &requests, connect);
        // Many of them still are valid, and many are not.
        assert!((400..3600).contains(&replies), "{replies}");
        // All sessions of the client are closed, and the server noticed that.
        ams_svc_user::sleep_thread(1);
        assert_eq!(simulation::open_handles(), before);
        assert_eq!(COUNTERS.len(), 0);

        let session = Session::new(server.connect(example.clone()).unwrap()).unwrap();
        assert_eq!(ExampleClient::from(&session).context(), Ok(0));
        drop(session);
        server.request_stop();
        thread.join();
    });
}

/// Damages requests to a server that forwards some of them to the example.
fn check_mitm(seed: u32, object: Option<ObjectId>) {
    simulation::run(|| {
        let requests = example_requests(object);
        let fixture = MitmFixture::new();
        let connect = || {
            let session = fixture.connect();
            let id = object.map(|_| convert_to_domain(&session));
            (session, id)
        };
        let before = simulation::open_handles();
        let replies = send_damaged(seed, 4000, &requests, connect);
        assert!((400..3600).contains(&replies), "{replies}");
        ams_svc_user::sleep_thread(1);
        assert_eq!(simulation::open_handles(), before);

        let session = Session::new(fixture.connect()).unwrap();
        assert_eq!(ExampleClient::from(&session).context(), Ok(0));
        drop(session);
        fixture.stop();
    });
}

/// Turns a session into a domain and returns the ID of its object.
fn convert_to_domain(session: &OwnedHandle) -> u32 {
    send(session, |message| {
        message.write(0, &CONVERT_TO_DOMAIN);
    })
    .unwrap();
    with_thread_local_region(|region| region.message_buffer().get_u32(8))
}

/// The control request that turns a session into a domain.
const CONVERT_TO_DOMAIN: Words = {
    let mut words = [0; WORDS];
    words[0] = 5;
    words[1] = 8;
    words[4] = u32::from_le_bytes(*b"SFCI");
    words
};

#[test]
fn survives_damaged_requests() {
    for seed in 0..3 {
        check_example(seed, None);
    }
}

#[test]
fn survives_damaged_requests_to_a_domain() {
    for seed in 100..103 {
        check_example(seed, Some(ObjectId(1)));
    }
}

#[test]
fn survives_damaged_requests_through_another_server() {
    check_mitm(300, None);
    check_mitm(400, Some(ObjectId(1)));
}

/// The kernel does not check where the list of a request is before it copies the reply.
#[test]
fn forwards_no_misplaced_receive_lists() {
    simulation::run(|| {
        let request = record(None, |it| {
            let client = ExampleClient::from(it);
            assert!(
                client
                    .reverse_auto(&[1; 0x900], 1, &mut [0; 0x900])
                    .is_err()
            );
        });
        let memory = shared(Mutex::new([0; MEMORY]));
        let (event, _) = create_event().unwrap();
        let fixture = MitmFixture::new();
        let session = fixture.connect();
        let mut replies = 0;
        for offset in 0..0x7FF {
            let result = send(&session, |message| {
                message.write(0, &request);
                repair(message, &mut TinyMt::from_seed(1), memory, event.raw());
                message.set_u32(1, request[1] | offset << 20);
            });
            match result {
                Ok(()) => replies += 1,
                Err(error) => assert_eq!(error, svc::INVALID_COMBINATION, "offset {offset}"),
            }
        }
        assert!(replies > 1, "{replies}");
        drop(session);
        fixture.stop();
    });
}

/// Every request says how long it is. A shorter one never reaches the command.
#[test]
fn refuses_requests_that_end_too_early() {
    simulation::run(|| {
        let requests = example_requests(None);
        let (server, thread) = start();
        let example = example();
        let memory = shared(Mutex::new([0; MEMORY]));
        let (event, _) = create_event().unwrap();
        for (number, request) in requests.iter().enumerate() {
            let raw_count = request[1] & 0x3FF;
            for count in 0..=raw_count {
                let session = server.connect(example.clone()).unwrap();
                let mut words = *request;
                words[1] = words[1] & !0x3FF | count;
                let result = send(&session, |message| {
                    message.write(0, &words);
                    // This seed keeps the handles.
                    repair(message, &mut TinyMt::from_seed(1), memory, event.raw());
                });
                // The receive list moves too, so the client stops with the reply in some cases.
                let is_complete = count == raw_count;
                assert_eq!(
                    result.is_ok(),
                    is_complete,
                    "request {number}, {count} words"
                );
            }
        }
        server.request_stop();
        thread.join();
    });
}

tipc_interface! {
    trait ISmall => SmallClient {
        [0] fn values(&self, a: u64, b: bool, c: u32) -> Result<(u32, bool)>;
        [1] fn copy(&self, a: u32, input: InBuffer<'_>, output: OutBuffer<'_>) -> Result<u32>;
        [2] fn take(&self, client: ClientProcessId, handle: CopyHandle) -> Result<bool>;
        [3] fn give(&self) -> Result<(OutMoveHandle, OutCopyHandle)>;
        [4] fn fail(&self) -> Result<u32>;
    }
}

struct Small;

impl ISmall for Small {
    fn values(&self, a: u64, b: bool, c: u32) -> Result<(u32, bool)> {
        Ok((c ^ a as u32, !b))
    }

    fn copy(&self, a: u32, input: InBuffer<'_>, mut output: OutBuffer<'_>) -> Result<u32> {
        let mut bytes = vec![0; input.len()];
        input.copy_to(&mut bytes);
        Ok(output.copy_from(&bytes) as u32 ^ a)
    }

    fn take(&self, client: ClientProcessId, handle: CopyHandle) -> Result<bool> {
        assert_eq!(client.0, PROCESS_ID);
        Ok(handle.0.is_some())
    }

    fn give(&self) -> Result<(OutMoveHandle, OutCopyHandle)> {
        let (writable, readable) = create_event()?;
        Ok((writable.into(), readable.into()))
    }

    fn fail(&self) -> Result<u32> {
        Err(Error::check(0x202).unwrap_err())
    }
}

#[test]
fn survives_damaged_requests_for_tipc() {
    for seed in 200..203 {
        simulation::run(|| {
            let (event, _) = create_event().unwrap();
            let requests = [
                record(None, |it| {
                    assert!(SmallClient::from(it).values(1, true, 2).is_err());
                }),
                record(None, |it| {
                    let result = SmallClient::from(it).copy(1, &[1; 0x20], &mut [0; 0x30]);
                    assert!(result.is_err());
                }),
                record(None, |it| {
                    assert!(
                        SmallClient::from(it)
                            .take(SendProcessId, event.raw())
                            .is_err()
                    );
                }),
                record(None, |it| assert!(SmallClient::from(it).give().is_err())),
                record(None, |it| assert!(SmallClient::from(it).fail().is_err())),
            ];
            let server = shared(TipcServer::<1, 4>::new());
            let thread = spawn("server", || server.run(0));
            let object = Object::<dyn ISmall>::from_static(&Small);
            let before = simulation::open_handles();
            let connect = || (server.connect(object.clone()).unwrap(), None);
            let replies = send_damaged(seed, 4000, &requests, connect);
            assert!((400..3600).contains(&replies), "{replies}");
            ams_svc_user::sleep_thread(1);
            assert_eq!(simulation::open_handles(), before);

            let client = SmallClient::from(TipcSession::new(connect().0));
            assert_eq!(client.values(1, true, 2), Ok((3, false)));
            drop(client);
            server.request_stop();
            thread.join();
        });
    }
}
