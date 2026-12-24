// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_core::address::PAGE_SIZE;
use ams_svc::ipc::{
    Descriptor, MapAliasAttribute, MapAliasDescriptor, MessageBuffer, MessageCounts, MessageHeader,
    MessageLayout, PointerDescriptor, ReceiveListCountType, ReceiveListEntry, SpecialHeader,
};

use super::*;
use crate::memory;
use crate::names::{self, Name};
use crate::object::{FromObject, Waitable};
use crate::port::Port;
use crate::session::{ClientSession, ServerSession, Session, UserBuffer};
use crate::sync::WaitError;

const NAME: Name = *b"test:port\0\0\0";

/// Runs a server and a client in two processes, with a session between them. Both
/// have to end. Nothing of them can be left.
fn run_pair(
    kernel: &Kernel,
    server: impl Fn(KRef<ServerSession>) + Send + Sync + 'static,
    client: impl Fn(KRef<ClientSession>) + Send + Sync + 'static,
) {
    let free = memory::get().manager().free_size();
    kernel.run(move || {
        let server = new_process(WITH_HEAP, &CALLS, move |_| {
            let (port, client_port) = Port::create(1, false, 0).unwrap();
            names::add(&NAME, &client_port).unwrap();
            drop(client_port);
            sync::wait(&[port.key()], Timeout::Forever).unwrap();
            let session = port.accept();
            drop(port);
            slab::destroy_closed();
            names::remove(&NAME).unwrap();
            let Some(KernelObject::ServerSession(session)) = session else {
                panic!("the port has another session");
            };
            server(session);
        });
        let client = new_process(WITH_HEAP, &CALLS, move |_| {
            let port = names::find(&NAME).unwrap();
            let session = port.connect(current::process().resource_limit());
            drop(port);
            let Ok(KernelObject::ClientSession(session)) = session else {
                panic!("the port has no session");
            };
            client(session);
        });
        run_process(&server);
        run_process(&client);
        wait_for_state(&client, ProcessState::TERMINATED);
        wait_for_state(&server, ProcessState::TERMINATED);
    });
    kernel.run(move || assert_eq!(memory::get().manager().free_size(), free));
}

fn message() -> MessageBuffer<'static> {
    control::current().user_region().unwrap().message_buffer()
}

fn wait(session: &ServerSession) -> Result<usize, WaitError> {
    sync::wait(&[session.key()], Timeout::Forever)
}

fn counts() -> MessageCounts {
    MessageCounts::default()
}

/// Writes the start of a message, and returns where its parts are.
fn begin(
    message: MessageBuffer<'_>,
    counts: MessageCounts,
    special: SpecialHeader,
) -> MessageLayout {
    let has_special_header = special != SpecialHeader::NONE;
    let header = MessageHeader::new(4, has_special_header, counts);
    message.set_header(header);
    message.set_special_header(special);
    MessageLayout::new(header, special)
}

fn write_words(words: &[u32]) {
    let raw = words.len();
    let layout = begin(
        message(),
        MessageCounts { raw, ..counts() },
        SpecialHeader::NONE,
    );
    message().write(layout.raw_data(), words);
}

fn read_words<const N: usize>() -> [u32; N] {
    let message = message();
    let header = message.header();
    assert_eq!(header.raw_count(), N);
    let mut words = [0; N];
    message.read(
        MessageLayout::new(header, message.special_header(header)).raw_data(),
        &mut words,
    );
    words
}

#[test]
fn a_server_answers_one_request_at_a_time() {
    let kernel = Kernel::new();
    let log = Log::default();
    let written = log.clone();
    kernel.run(move || {
        let process = new_process(BITS_64, &CALLS, move |_| {
            let sends = add_function({
                let log = log.clone();
                move |arguments| {
                    let handle = Handle(arguments[0] as u32);
                    let session: KRef<ClientSession> = current::process().get(handle).unwrap();
                    let number = (arguments[0] >> 32) as u32;
                    write_words(&[number, 7]);
                    log.add(format!("send {number}"));
                    session.send(None).unwrap();
                    log.add(format!("got {:?}", read_words::<1>()));
                }
            });
            let process = current::process();
            let limit = process.resource_limit();
            let (server, client) = Session::create(limit).unwrap();
            assert_eq!(limit.accounts().current(Resource::Sessions), 1);
            assert_eq!(server.receive(None), Err(svc::NOT_FOUND));
            assert_eq!(server.reply(None), Err(svc::INVALID_STATE));
            let poll = || sync::wait(&[server.key()], Timeout::Poll);
            assert_eq!(poll(), Err(svc::TIMED_OUT.into()));

            let handle = process.add_handle(KernelObject::ClientSession(client));
            let handle = handle.unwrap();
            for number in 1..=2 {
                let argument = number << 32 | u64::from(handle.0);
                Thread::run(&new_thread(43, sends, argument).unwrap()).unwrap();
            }
            for number in 1..=2 {
                assert_eq!(poll(), Ok(0));
                server.receive(None).unwrap();
                assert_eq!(read_words(), [number, 7]);
                assert_eq!(poll(), Err(svc::TIMED_OUT.into()));
                assert_eq!(server.receive(None), Err(svc::NOT_FOUND));
                write_words(&[number + 100]);
                log.add("reply");
                server.reply(None).unwrap();
                assert_eq!(server.reply(None), Err(svc::INVALID_STATE));
            }
            process.remove_handle(handle).unwrap();
            slab::destroy_closed();
            assert_eq!(poll(), Ok(0));
            assert_eq!(server.receive(None), Err(svc::SESSION_CLOSED));
            drop(server);
            slab::destroy_closed();
            assert_eq!(limit.accounts().current(Resource::Sessions), 0);
        });
        run_to_end(&process);
    });
    let expected = [
        "send 1",
        "send 2",
        "reply",
        "got [101]",
        "reply",
        "got [102]",
    ];
    assert_eq!(written.take(), expected);
}

#[test]
fn messages_have_ids_handles_and_buffers() {
    const POINTER: usize = 0x10;
    const SENT: usize = 0x1234;
    const SENT_SIZE: usize = 0x2100;
    const RECEIVED: usize = 0x5FF8;
    const RECEIVED_SIZE: usize = 0x2010;
    const EXCHANGED: usize = 0xA100;
    const EXCHANGED_SIZE: usize = 0x20;
    const LIST: usize = 0xC008;

    fn last(start: usize, size: usize) -> usize {
        start + size - 4
    }

    let kernel = Kernel::new();
    let server = |session: KRef<ServerSession>| {
        let heap = heap();
        let process = current::process();
        let message = message();
        let prepared = MessageCounts {
            receive_list: ReceiveListCountType(3),
            ..counts()
        };
        let layout = begin(message, prepared, SpecialHeader::NONE);
        message.set(
            layout.receive_list(),
            ReceiveListEntry::new(heap.get() + 8, 0x40),
        );
        wait(&session).unwrap();
        session.receive(None).unwrap();

        let header = message.header();
        let special = message.special_header(header);
        let layout = MessageLayout::new(header, special);
        let index = layout.special_data();
        let client: KRef<Process> = process.get(message.handle(index + 3)).unwrap();
        let thread: KRef<Thread> = process.get(message.handle(index + 4)).unwrap();
        assert_eq!(message.get_u64(index), client.id());
        assert_ne!(client.id(), process.id());
        assert!(thread.process().unwrap().is(&client));
        process
            .get::<WritableEvent>(message.handle(index + 2))
            .unwrap()
            .0
            .signal();
        assert_eq!(message.handle(index + 5), Handle::INVALID);

        let pointer: PointerDescriptor = message.get(layout.pointer_descriptors());
        assert_eq!((pointer.address(), pointer.size()), (heap.get() + 8, 16));
        assert_eq!(user::read(heap + 8), Ok(*b"0123456789abcdef"));

        let buffers: [MapAliasDescriptor; 3] =
            std::array::from_fn(|index| message.get(layout.map_alias_descriptors() + index * 3));
        let [sent, received, exchanged] = buffers.map(|it| ProcessAddress::new(it.address()));
        assert_eq!(sent.offset_in(PAGE_SIZE), SENT % PAGE_SIZE);
        assert_eq!(read_user(sent), 1);
        assert_eq!(read_user(sent + SENT_SIZE - 4), 2);
        assert!(user::write(sent, &0_u32).is_err());
        // The parts of pages that the client has not lent stay secret.
        assert_eq!(read_user(sent.align_down(PAGE_SIZE)), 0);
        assert_eq!(read_user(received), 0);
        write_user(received, [10]);
        write_user(received + PAGE_SIZE, [11]);
        write_user(received + RECEIVED_SIZE - 4, [12]);
        assert_eq!(read_user(exchanged), 5);
        write_user(exchanged, [15]);
        let thread = (client.page_table(), process.page_table());
        assert_eq!(thread.0.size_of_state(ams_kern_core::memory::State::IPC), 0);
        assert!(thread.1.size_of_state(ams_kern_core::memory::State::IPC) > 0);

        let event = Event::new(&process).unwrap();
        event.signal();
        let handle = process.add_handle(KernelObject::ReadableEvent(event));
        let handle = handle.unwrap();
        let reply = MessageCounts {
            pointers: 1,
            raw: 1,
            ..counts()
        };
        let layout = begin(message, reply, SpecialHeader::new(false, 0, 1));
        message.set_handle(layout.special_data(), handle);
        let pointer = PointerDescriptor::new(heap.get() + 8, 16, 0);
        message.set(layout.pointer_descriptors(), pointer);
        message.set_u32(layout.raw_data(), 77);
        session.reply(None).unwrap();
        assert_eq!(process.remove_handle(handle), Err(svc::INVALID_HANDLE));
        assert!(user::read::<u32>(received).is_err());
        assert_eq!(thread.1.size_of_state(ams_kern_core::memory::State::IPC), 0);
    };
    let client = |session: KRef<ClientSession>| {
        let heap = heap();
        let process = current::process();
        user::write(heap + POINTER, b"0123456789abcdef").unwrap();
        write_user(heap + SENT - 4, [99, 1]);
        write_user(heap + last(SENT, SENT_SIZE), [2]);
        for offset in [RECEIVED - 4, RECEIVED, RECEIVED + RECEIVED_SIZE] {
            write_user(heap + offset, [3]);
        }
        write_user(heap + EXCHANGED, [5]);
        let event = Event::new(&process).unwrap();
        let handle = process
            .add_handle(KernelObject::WritableEvent(event.clone()))
            .unwrap();

        let request = MessageCounts {
            pointers: 1,
            sends: 1,
            receives: 1,
            exchanges: 1,
            raw: 1,
            receive_list: ReceiveListCountType::TO_SINGLE_BUFFER,
        };
        let message = message();
        let layout = begin(message, request, SpecialHeader::new(true, 4, 0));
        let mut index = message.set_u64(layout.special_data(), 1234);
        for handle in [
            handle,
            Handle::CURRENT_PROCESS,
            Handle::CURRENT_THREAD,
            Handle::INVALID,
        ] {
            index = message.set_handle(index, handle);
        }
        index = message.set(index, PointerDescriptor::new((heap + POINTER).get(), 16, 0));
        for (offset, size) in [
            (SENT, SENT_SIZE),
            (RECEIVED, RECEIVED_SIZE),
            (EXCHANGED, EXCHANGED_SIZE),
        ] {
            let address = (heap + offset).get();
            let buffer = MapAliasDescriptor::new(address, size as u64, MapAliasAttribute::IPC);
            index = message.set(index, buffer);
        }
        index = message.set_u32(index, 42);
        message.set(index, ReceiveListEntry::new((heap + LIST).get(), 0x20));
        session.send(None).unwrap();

        assert!(sched::lock().is_signaled(event.key()));
        let header = message.header();
        let special = message.special_header(header);
        let layout = MessageLayout::new(header, special);
        assert_eq!(message.get_u32(layout.raw_data()), 77);
        let moved = message.handle(layout.special_data());
        let moved: ReadableEvent = process.get(moved).unwrap();
        assert_eq!(moved.0.reset(), Ok(()));
        // The data starts at a multiple of 16.
        let pointer: PointerDescriptor = message.get(layout.pointer_descriptors());
        assert_eq!(pointer.address(), (heap + LIST + 8).get());
        assert_eq!(user::read(heap + LIST + 8), Ok(*b"0123456789abcdef"));
        let around = [RECEIVED - 4, RECEIVED, RECEIVED + PAGE_SIZE];
        assert_eq!(around.map(|offset| read_user(heap + offset)), [3, 10, 11]);
        let end = last(RECEIVED, RECEIVED_SIZE);
        assert_eq!(
            [end, end + 4].map(|offset| read_user(heap + offset)),
            [12, 3]
        );
        assert_eq!(read_user(heap + EXCHANGED), 15);
        write_user(heap + SENT + PAGE_SIZE, [1]);
        write_user(heap + RECEIVED + PAGE_SIZE, [1]);
    };
    run_pair(&kernel, server, client);
}

#[test]
fn damaged_requests_only_hurt_their_client() {
    const HANDLE: Handle = Handle(0x1234);
    let kernel = Kernel::new();
    let log = Log::default();
    let written = log.clone();
    let server = move |session: KRef<ServerSession>| {
        let process = current::process();
        let num_handles = process.handle_counts().0;
        loop {
            let prepared = MessageCounts {
                receive_list: ReceiveListCountType(4),
                ..counts()
            };
            let layout = begin(message(), prepared, SpecialHeader::NONE);
            let list = message().set(layout.receive_list(), ReceiveListEntry::new(0x1000, 0x10));
            message().set(list, ReceiveListEntry::new(0x1000, 0x8));
            if wait(&session).is_err() {
                return;
            }
            let result = session.receive(None);
            let header = message().header();
            let is_prepared = header == MessageHeader::new(4, false, prepared);
            match result {
                Err(svc::NOT_FOUND) => assert!(is_prepared),
                Err(svc::RECEIVE_LIST_BROKEN) => log.add("broken"),
                Err(svc::SESSION_CLOSED) => return,
                _ => panic!("the server got {result:?}"),
            }
            assert_eq!(process.handle_counts().0, num_handles);
        }
    };
    let client = |session: KRef<ClientSession>| {
        let heap = heap();
        let process = current::process();
        let send = |message_counts, special, words: &[u32]| {
            begin(message(), message_counts, special);
            message().write(2 + special.header_words(), words);
            session.send(None).unwrap_err()
        };
        let pointers = MessageCounts {
            pointers: 1,
            ..counts()
        };
        let none = SpecialHeader::NONE;
        let error = send(counts(), SpecialHeader::new(false, 1, 0), &[HANDLE.0]);
        assert_eq!(error, svc::INVALID_HANDLE);
        let error = send(counts(), SpecialHeader::new(false, 0, 1), &[HANDLE.0]);
        assert_eq!(error, svc::INVALID_COMBINATION);

        // The list has two entries, and the second one is too small.
        let pointer = |address: ProcessAddress, index| {
            PointerDescriptor::new(address.get(), 16, index).into_words()
        };
        for index in [1, 2] {
            let error = send(pointers, none, &pointer(heap, index));
            assert_eq!(error, svc::OUT_OF_RESOURCE);
        }
        let bad_source = pointer(ProcessAddress::new(0x3000), 0);
        let error = send(pointers, none, &bad_source);
        assert_eq!(error, svc::INVALID_CURRENT_MEMORY);

        // Handles that already arrived are closed again.
        let special = SpecialHeader::new(true, 1, 0);
        let mut words = [0, 0, Handle::CURRENT_PROCESS.0, 0, 0];
        words[3..].copy_from_slice(&bad_source);
        let error = send(pointers, special, &words);
        assert_eq!(error, svc::INVALID_CURRENT_MEMORY);

        // The first buffer is already mapped when the second one fails.
        let buffers = MessageCounts {
            exchanges: 2,
            ..counts()
        };
        let good = MapAliasDescriptor::new(heap.get(), 0x2000, MapAliasAttribute::IPC);
        let bad = MapAliasDescriptor::new(heap.get() + 0x4000, 0x1000, MapAliasAttribute(2));
        let error = send(
            buffers,
            none,
            &[good, bad].map(|it| it.into_words()).concat(),
        );
        assert_eq!(error, svc::INVALID_COMBINATION);
        write_user(heap, [1]);
        let free = MapAliasDescriptor::new(0x5000, 0x1000, MapAliasAttribute::IPC);
        let error = send(
            buffers,
            none,
            &[good, free].map(|it| it.into_words()).concat(),
        );
        assert_eq!(error, svc::INVALID_CURRENT_MEMORY);
        write_user(heap, [2]);

        // A message whose receive list hides how long it is.
        let words = [4 | 15 << 16 | 15 << 20, 2 << 20 | 1023];
        message().write(0, &words);
        assert_eq!(session.send(None), Err(svc::MESSAGE_TOO_LARGE));

        // A message that does not fit in the thread local region of the server.
        let raw = MessageCounts {
            raw: 100,
            ..counts()
        };
        write_user(heap, MessageHeader::new(4, false, raw).into_words());
        let buffer = UserBuffer::lock(&process, heap, PAGE_SIZE).unwrap();
        assert!(user::read::<u32>(heap).is_err());
        assert_eq!(session.send(Some(&buffer)), Err(svc::MESSAGE_TOO_LARGE));
        buffer.unlock(&process).unwrap();
        assert_eq!(read_user(heap), 4);
    };
    run_pair(&kernel, server, client);
    assert_eq!(written.take(), ["broken"; 7]);
}

#[test]
fn damaged_replies_are_errors_for_the_client() {
    let kernel = Kernel::new();
    let server = |session: KRef<ServerSession>| {
        let process = current::process();
        let reply = |message_counts, removed| {
            wait(&session).unwrap();
            session.receive(None).unwrap();
            let layout = begin(message(), message_counts, SpecialHeader::new(false, 0, 1));
            let event = Event::new(&process).unwrap();
            let handle = process.add_handle(KernelObject::ReadableEvent(event));
            let handle = handle.unwrap();
            message().set_handle(layout.special_data(), handle);
            let pointer = PointerDescriptor::new(0x5000, 1, 0);
            message().set(layout.pointer_descriptors(), pointer);
            session.reply(None).unwrap();
            assert_eq!(process.remove_handle(handle), removed);
        };
        let sends = MessageCounts {
            sends: 1,
            ..counts()
        };
        reply(sends, Err(svc::INVALID_HANDLE));
        let pointers = MessageCounts {
            pointers: 1,
            ..counts()
        };
        reply(pointers, Err(svc::INVALID_HANDLE));
        reply(pointers, Err(svc::INVALID_HANDLE));
        // The handles are only closed if the headers fit.
        let raw = MessageCounts {
            raw: 1000,
            ..counts()
        };
        reply(raw, Ok(()));
    };
    let client = |session: KRef<ClientSession>| {
        let process = current::process();
        let num_handles = process.handle_counts().0;
        // A list with an entry at the address zero is as good as none.
        let list = MessageCounts {
            receive_list: ReceiveListCountType::TO_SINGLE_BUFFER,
            ..counts()
        };
        for (request, error) in [
            (counts(), svc::INVALID_COMBINATION),
            (counts(), svc::OUT_OF_RESOURCE),
            (list, svc::OUT_OF_RESOURCE),
            (counts(), svc::INVALID_COMBINATION),
        ] {
            let layout = begin(message(), request, SpecialHeader::NONE);
            message().set(layout.receive_list(), ReceiveListEntry::new(0, 0x100));
            assert_eq!(session.send(None), Err(error));
            assert_eq!(process.handle_counts().0, num_handles);
        }
    };
    run_pair(&kernel, server, client);
}

#[test]
fn raw_data_can_be_longer_than_the_layout() {
    const RAW: usize = 70;
    // The receive list starts right after the headers.
    const OFFSET: u32 = 2 << 20;
    let kernel = Kernel::new();
    let server = |session: KRef<ServerSession>| {
        let process = current::process();
        let address = heap();
        write_user(address, [0; 2]);
        let buffer = UserBuffer::lock(&process, address, PAGE_SIZE).unwrap();
        wait(&session).unwrap();
        session.receive(Some(&buffer)).unwrap();
        write_words(&[]);
        session.reply(None).unwrap();
        // Descriptors behind the buffer of the client are not read.
        wait(&session).unwrap();
        assert_eq!(session.receive(Some(&buffer)), Err(svc::NOT_FOUND));
        buffer.unlock(&process).unwrap();
        let words = [0, 1, 2, 63].map(|index| read_user(address + index * 4));
        assert_eq!(words, [4, OFFSET | RAW as u32, 1002, 1063]);
    };
    let client = |session: KRef<ClientSession>| {
        message().write(0, &[4, OFFSET | RAW as u32]);
        for index in 2..64 {
            message().set_u32(index, 1000 + index as u32);
        }
        // The server gets the message, but the same header cannot take a reply.
        assert_eq!(session.send(None), Err(svc::INVALID_COMBINATION));
        message().write(0, &[4 | 15 << 20 | 15 << 24, OFFSET]);
        assert_eq!(session.send(None), Err(svc::INVALID_COMBINATION));
    };
    run_pair(&kernel, server, client);
}

#[test]
fn long_messages_have_their_own_buffers() {
    const RAW: usize = 1023;
    const SIZE: usize = 2 * PAGE_SIZE;
    const FIRST: usize = 5;

    /// Writes a message that does not fit in one page.
    fn write(buffer: ProcessAddress, first: u32) {
        let header = MessageHeader::new(
            4,
            true,
            MessageCounts {
                raw: RAW,
                ..counts()
            },
        );
        write_user(buffer, header.into_words());
        write_user(buffer + 8, [1, 0, 0]);
        write_user(
            buffer + FIRST * 4,
            (0..RAW as u32).map(|index| first + index),
        );
    }
    fn check(buffer: ProcessAddress, first: u32) {
        for index in [0, 1018, 1019, RAW - 1] {
            let word = read_user(buffer + (FIRST + index) * 4);
            assert_eq!(word, first + index as u32);
        }
    }

    let kernel = Kernel::new();
    let server = |session: KRef<ServerSession>| {
        let process = current::process();
        let address = heap();
        let lock = || UserBuffer::lock(&process, address, SIZE).unwrap();
        write_user(address, [0; 2]);
        let buffer = lock();
        wait(&session).unwrap();
        session.receive(Some(&buffer)).unwrap();
        buffer.unlock(&process).unwrap();
        check(address, 1000);
        write(address, 5000);
        let buffer = lock();
        session.reply(Some(&buffer)).unwrap();

        // From a thread local region to a buffer and back.
        wait(&session).unwrap();
        session.receive(Some(&buffer)).unwrap();
        buffer.unlock(&process).unwrap();
        assert_eq!(read_user(address + 8), 21);
        write_user(address + 8, [22]);
        let buffer = lock();
        session.reply(Some(&buffer)).unwrap();
        buffer.unlock(&process).unwrap();

        // From a buffer to a thread local region and back.
        write_words(&[]);
        wait(&session).unwrap();
        session.receive(None).unwrap();
        assert_eq!(read_words(), [31]);
        write_words(&[32]);
        session.reply(None).unwrap();
    };
    let client = |session: KRef<ClientSession>| {
        let process = current::process();
        let address = heap();
        write(address, 1000);
        let buffer = UserBuffer::lock(&process, address, SIZE).unwrap();
        session.send(Some(&buffer)).unwrap();
        buffer.unlock(&process).unwrap();
        check(address, 5000);

        write_words(&[21]);
        session.send(None).unwrap();
        assert_eq!(read_words(), [22]);

        let raw = MessageCounts { raw: 1, ..counts() };
        write_user(address, MessageHeader::new(4, false, raw).into_words());
        write_user(address + 8, [31]);
        let buffer = UserBuffer::lock(&process, address, SIZE).unwrap();
        session.send(Some(&buffer)).unwrap();
        buffer.unlock(&process).unwrap();
        assert_eq!(read_user(address + 8), 32);
    };
    run_pair(&kernel, server, client);
}

#[test]
fn clients_can_continue_before_the_reply() {
    let kernel = Kernel::new();
    let server = |session: KRef<ServerSession>| {
        wait(&session).unwrap();
        session.receive(None).unwrap();
        assert_eq!(read_words(), [1]);
        write_words(&[2]);
        session.reply(None).unwrap();
        // The server ends with one request that it has received, and one that it has
        // not.
        wait(&session).unwrap();
        session.receive(None).unwrap();
    };
    let client = |session: KRef<ClientSession>| {
        let process = current::process();
        let start = heap();
        let requests: [_; 3] = std::array::from_fn(|index| {
            let address = start + index * PAGE_SIZE;
            let raw = MessageCounts { raw: 1, ..counts() };
            write_user(address, MessageHeader::new(4, false, raw).into_words());
            write_user(address + 8, [1]);
            let buffer = UserBuffer::lock(&process, address, PAGE_SIZE).unwrap();
            let event = Event::new(&process).unwrap();
            session.send_async(&buffer, event.clone()).unwrap();
            assert!(user::read::<u32>(address).is_err());
            (address, event)
        });
        let results = requests.map(|(address, event)| {
            sync::wait(&[event.key()], Timeout::Forever).unwrap();
            [0, 4, 8].map(|offset| read_user(address + offset))
        });
        let closed = [0, 0, svc::SESSION_CLOSED.raw()];
        assert_eq!(results, [[4, 1, 2], closed, closed]);
        let buffer = UserBuffer::lock(&process, start, PAGE_SIZE).unwrap();
        let event = Event::new(&process).unwrap();
        let result = session.send_async(&buffer, event);
        assert_eq!(result, Err(svc::SESSION_CLOSED));
        buffer.unlock(&process).unwrap();
    };
    run_pair(&kernel, server, client);
}

#[test]
fn a_client_can_end_while_the_server_works() {
    let kernel = Kernel::new();
    let server = |session: KRef<ServerSession>| {
        let process = current::process();
        wait(&session).unwrap();
        session.receive(None).unwrap();
        let message = message();
        let header = message.header();
        let layout = MessageLayout::new(header, message.special_header(header));
        let client = message.handle(layout.special_data());
        let client: KRef<Process> = process.get(client).unwrap();
        let buffer: MapAliasDescriptor = message.get(layout.map_alias_descriptors());
        let buffer = ProcessAddress::new(buffer.address());
        write_user(buffer, [1]);
        client.terminate(5).unwrap();
        write_user(buffer, [2]);
        slab::destroy_closed();
        write_words(&[]);
        assert_eq!(session.reply(None), Err(svc::SESSION_CLOSED));
        assert!(user::read::<u32>(buffer).is_err());
        assert_eq!(wait(&session), Ok(0));
    };
    let client = |session: KRef<ClientSession>| {
        let process = current::process();
        let request = MessageCounts {
            receives: 1,
            ..counts()
        };
        let layout = begin(message(), request, SpecialHeader::new(false, 1, 0));
        message().set_handle(layout.special_data(), Handle::CURRENT_PROCESS);
        let buffer = MapAliasDescriptor::new(heap().get() + 8, 0x3000, MapAliasAttribute::IPC);
        message().set(layout.map_alias_descriptors(), buffer);
        assert_eq!(session.send(None), Err(svc::TERMINATION_REQUESTED));
        assert_eq!(process.state(), ProcessState::TERMINATING);
    };
    run_pair(&kernel, server, client);
}

#[test]
fn waiting_servers_learn_that_the_client_is_gone() {
    let kernel = Kernel::new();
    let server = |session: KRef<ServerSession>| {
        let event = Event::new(&current::process()).unwrap();
        let thread = current::thread();
        let mut objects = thread.wait_objects();
        for object in [
            KernelObject::ReadableEvent(event.clone()),
            KernelObject::ServerSession(session),
        ] {
            objects.push(Waitable::from_object(&object).unwrap());
        }
        let error = WaitError {
            error: svc::SESSION_CLOSED,
            index: Some(1),
        };
        assert_eq!(objects.wait(Timeout::Forever), Err(error));
        assert_eq!(objects.wait(Timeout::Forever), Ok(1));
        assert!(objects.get::<ServerSession>(0).is_none());
        let session = objects.get::<ServerSession>(1).unwrap();
        assert_eq!(session.receive(None), Err(svc::SESSION_CLOSED));
        assert_eq!(event.count(), 2);
        drop(objects);
        assert_eq!(event.count(), 1);
        assert!(thread.wait_objects().get::<Event>(0).is_none());
    };
    run_pair(&kernel, server, |_| {
        thread::sleep(Timeout::Poll);
        sched::lock().yield_current_thread(ams_svc::YieldType::WITHOUT_CORE_MIGRATION);
    });
}

#[test]
fn many_buffers_need_more_memory() {
    const NUM_BUFFERS: usize = 15;
    let kernel = Kernel::new();
    let server = |session: KRef<ServerSession>| {
        for _ in 0..2 {
            write_words(&[]);
            wait(&session).unwrap();
            if let Err(error) = session.receive(None) {
                assert_eq!(error, svc::RECEIVE_LIST_BROKEN);
                continue;
            }
            for index in 0..NUM_BUFFERS {
                let buffer: MapAliasDescriptor = message().get(2 + index * 3);
                write_user(ProcessAddress::new(buffer.address()), [index as u32]);
            }
            write_words(&[]);
            session.reply(None).unwrap();
        }
    };
    let client = |session: KRef<ClientSession>| {
        let heap = heap();
        let send = || {
            let request = MessageCounts {
                receives: NUM_BUFFERS,
                ..counts()
            };
            let mut index = begin(message(), request, SpecialHeader::NONE).raw_data();
            index -= NUM_BUFFERS * MapAliasDescriptor::WORDS;
            for buffer in 0..NUM_BUFFERS {
                let address = heap.get() + (buffer * PAGE_SIZE) as u64 + 0x10;
                let buffer = MapAliasDescriptor::new(address, 8, MapAliasAttribute::NON_SECURE_IPC);
                index = message().set(index, buffer);
            }
            session.send(None)
        };
        assert_eq!(send(), Err(svc::OUT_OF_MEMORY));
        kernel::set_settings(Settings::DYNAMIC_RESOURCE_LIMITS);
        assert_eq!(send(), Ok(()));
        for index in 0..NUM_BUFFERS {
            assert_eq!(read_user(heap + index * PAGE_SIZE + 0x10), index as u32);
        }
    };
    run_pair(&kernel, server, client);
}
