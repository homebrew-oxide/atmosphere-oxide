// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Checks that sessions, ports and mapped memory follow the rules of the real kernel.

#![cfg(not(target_os = "horizon"))]

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc;

use ams_results::svc;
use ams_svc_user::ipc::{
    Descriptor, MapAliasAttribute, MapAliasDescriptor, MessageBuffer, MessageCounts, MessageHeader,
    MessageLayout, PointerDescriptor, ReceiveListCountType, ReceiveListEntry, SpecialHeader,
};
use ams_svc_user::simulation::{PROCESS_ID, now, open_handles, run, run_shuffled};
use ams_svc_user::*;

/// Runs a closure on a new thread.
fn spawn(priority: i32, main: impl FnOnce() + 'static) -> OwnedHandle {
    type Main = Box<dyn FnOnce()>;
    extern "C-unwind" fn entry(argument: usize) -> ! {
        let main = std::ptr::with_exposed_provenance_mut::<Main>(argument);
        // SAFETY: `spawn` leaked it for this thread.
        let main = unsafe { Box::from_raw(main) };
        main();
        // SAFETY: Nothing uses the stack any more.
        unsafe { exit_thread() }
    }
    let main: Box<Main> = Box::new(Box::new(main));
    let argument = Box::into_raw(main).expose_provenance();
    // SAFETY: The entry point takes this argument. Only one thread runs at a time.
    let thread = unsafe { create_thread(entry, argument, std::ptr::null_mut(), priority, 0) };
    let thread = thread.unwrap();
    start_thread(thread.raw()).unwrap();
    thread
}

fn join(thread: OwnedHandle) {
    wait_synchronization_single(thread.raw(), -1).unwrap();
}

fn with_message<R>(f: impl FnOnce(MessageBuffer<'_>) -> R) -> R {
    with_thread_local_region(|region| f(MessageBuffer::new(&region.message_buffer)))
}

/// The parts of a message.
#[derive(Clone, Default)]
struct Parts<'a> {
    process_id: Option<u64>,
    copies: Vec<Handle>,
    moves: Vec<Handle>,
    /// Data for pointer descriptors, by index.
    pointers: Vec<(usize, &'a [u8])>,
    sends: Vec<*const [u8]>,
    receives: Vec<*const [u8]>,
    exchanges: Vec<*const [u8]>,
    raw: Vec<u32>,
    receive_list: ReceiveListCountType,
    entries: Vec<*const [u8]>,
}

impl Parts<'_> {
    fn write(&self) {
        with_message(|message| self.write_to(message));
    }

    fn write_to(&self, message: MessageBuffer<'_>) {
        let has_special_header =
            self.process_id.is_some() || !self.copies.is_empty() || !self.moves.is_empty();
        let header = MessageHeader::new(
            4,
            has_special_header,
            MessageCounts {
                pointers: self.pointers.len(),
                sends: self.sends.len(),
                receives: self.receives.len(),
                exchanges: self.exchanges.len(),
                raw: self.raw.len(),
                receive_list: self.receive_list,
            },
        );
        let mut offset = message.set_header(header);
        if has_special_header {
            offset = message.set_special_header(SpecialHeader::new(
                self.process_id.is_some(),
                self.copies.len(),
                self.moves.len(),
            ));
        }
        if let Some(id) = self.process_id {
            offset = message.set_u64(offset, id);
        }
        for &handle in self.copies.iter().chain(&self.moves) {
            offset = message.set_handle(offset, handle);
        }
        for &(index, data) in &self.pointers {
            let address = descriptor_address(data);
            offset = message.set(offset, PointerDescriptor::new(address, data.len(), index));
        }
        for &memory in self
            .sends
            .iter()
            .chain(&self.receives)
            .chain(&self.exchanges)
        {
            let (address, size) = (descriptor_address(memory), memory.len() as u64);
            let descriptor = MapAliasDescriptor::new(address, size, MapAliasAttribute::IPC);
            offset = message.set(offset, descriptor);
        }
        offset = message.write(offset, &self.raw);
        for &entry in &self.entries {
            let address = descriptor_address(entry);
            offset = message.set(offset, ReceiveListEntry::new(address, entry.len()));
        }
    }
}

fn raw(words: &[u32]) -> Parts<'static> {
    Parts {
        raw: words.to_vec(),
        ..Parts::default()
    }
}

/// What arrived in a message buffer.
#[derive(Debug)]
struct Arrived {
    process_id: Option<u64>,
    handles: Vec<Handle>,
    pointers: Vec<PointerDescriptor>,
    buffers: Vec<MapAliasDescriptor>,
    raw: Vec<u32>,
}

impl Arrived {
    fn read() -> Self {
        with_message(Self::read_from)
    }

    fn read_from(message: MessageBuffer<'_>) -> Self {
        let header = message.header();
        let special = message.special_header(header);
        let layout = MessageLayout::new(header, special);
        let handles = special.copy_handle_count() + special.move_handle_count();
        let first_handle = layout.pointer_descriptors() - handles;
        let descriptors = layout.pointer_descriptors();
        let buffers = layout.map_alias_descriptors();
        let mut raw = vec![0; header.raw_count()];
        message.read(layout.raw_data(), &mut raw);
        Self {
            process_id: (special.has_process_id()).then(|| message.get_u64(layout.special_data())),
            handles: (0..handles)
                .map(|index| message.handle(first_handle + index))
                .collect(),
            pointers: (0..header.pointer_count())
                .map(|index| message.get(descriptors + index * PointerDescriptor::WORDS))
                .collect(),
            buffers: (0..header.map_alias_count())
                .map(|index| message.get(buffers + index * MapAliasDescriptor::WORDS))
                .collect(),
            raw,
        }
    }
}

fn bytes(address: u64, size: usize) -> Vec<u8> {
    // SAFETY: The tests only ask for memory from descriptors of a message that is still in use.
    unsafe { std::slice::from_raw_parts(descriptor_pointer(address), size) }.to_vec()
}

fn fill(descriptor: MapAliasDescriptor, value: u8) {
    let memory = descriptor_pointer(descriptor.address());
    // SAFETY: The client lent this memory for writing.
    unsafe { memory.write_bytes(value, descriptor.size() as usize) };
}

fn send(session: Handle, parts: &Parts<'_>) -> Result {
    parts.write();
    // SAFETY: The buffers live longer than the call.
    unsafe { send_sync_request(session) }
}

fn receive_with(handles: &[Handle], list: &Parts<'_>, timeout: i64) -> (Result, i32) {
    list.write();
    // SAFETY: The receive list outlives the request.
    unsafe { reply_and_receive(handles, Handle::INVALID, timeout) }
}

fn receive(handles: &[Handle]) -> (Result, i32) {
    receive_with(handles, &Parts::default(), -1)
}

fn reply(session: Handle, parts: &Parts<'_>) -> (Result, i32) {
    parts.write();
    // SAFETY: The buffers live longer than the call.
    unsafe { reply_and_receive(&[], session, 0) }
}

const DONE: (Result, i32) = (Err(svc::TIMED_OUT), -1);

/// Handles one request on a new session. Returns the result of the client and its reply.
fn serve(
    request: &Parts<'_>,
    list: &Parts<'_>,
    server: impl FnOnce(Arrived) -> Parts<'static>,
) -> (Result, Arrived) {
    let (server_end, client) = create_session(false, 0).unwrap();
    // The scope of a test ends after the thread.
    let request = request as *const Parts<'_> as usize;
    let (sender, result) = mpsc::channel();
    let thread = spawn(44, move || {
        // SAFETY: The caller waits for this thread.
        let request = unsafe { &*(request as *const Parts<'_>) };
        let result = send(client.raw(), request);
        sender.send((result, Arrived::read())).unwrap();
    });
    if receive_with(&[server_end.raw()], list, -1) == (Ok(()), 0) {
        let parts = server(Arrived::read());
        assert_eq!(reply(server_end.raw(), &parts), DONE);
    }
    join(thread);
    result.recv().unwrap()
}

#[test]
fn messages_carry_data_handles_and_the_process_id() {
    run(|| {
        let (writable, readable) = create_event().unwrap();
        let (session, session_client) = create_session(false, 0).unwrap();
        let before = open_handles();
        let request = Parts {
            process_id: Some(0),
            copies: vec![
                writable.raw(),
                Handle::INVALID,
                Handle::CURRENT_PROCESS,
                Handle::CURRENT_THREAD,
            ],
            ..raw(&[1, 2, 3])
        };
        let moved = session.raw();
        let (result, answer) = serve(&request, &Parts::default(), |request| {
            assert_eq!(request.process_id, Some(PROCESS_ID));
            assert_eq!(request.raw, [1, 2, 3]);
            assert_ne!(request.handles[0], writable.raw());
            assert_eq!(request.handles[1], Handle::INVALID);
            signal_event(request.handles[0]).unwrap();
            assert_eq!(process_id(request.handles[2]), Ok(PROCESS_ID));
            // The thread is the client, not the server.
            assert_ne!(
                thread_id(request.handles[3]),
                thread_id(Handle::CURRENT_THREAD)
            );
            for handle in [0, 2, 3].map(|index| request.handles[index]) {
                // SAFETY: The message handed them over.
                unsafe { close_handle(handle) }.unwrap();
            }
            Parts {
                moves: vec![moved],
                ..raw(&[4, 5])
            }
        });
        assert_eq!(result, Ok(()));
        assert_eq!(answer.raw, [4, 5]);
        reset_signal(readable.raw()).unwrap();

        // The handle moved, and both sessions of the test are gone except for it.
        assert_eq!(open_handles(), before);
        // SAFETY: The server moved it to the client. The old value is stale.
        unsafe { close_handle(answer.handles[0]) }.unwrap();
        assert_eq!(session.close(), Err(svc::INVALID_HANDLE));
        assert_eq!(
            send(session_client.raw(), &raw(&[])),
            Err(svc::SESSION_CLOSED)
        );
    });
}

#[test]
fn a_replaced_service_can_pass_on_a_process_id() {
    run(|| {
        for (id, expected) in [
            (0xFFFE_0000_0000_0123, 0x123),
            (0xFFFF_0000_0000_0123, PROCESS_ID),
        ] {
            let request = Parts {
                process_id: Some(id),
                ..Parts::default()
            };
            let (result, _) = serve(&request, &Parts::default(), |request| {
                assert_eq!(request.process_id, Some(expected));
                Parts::default()
            });
            assert_eq!(result, Ok(()));
        }
    });
}

#[test]
fn pointer_data_goes_where_the_receive_list_says() {
    run(|| {
        let request = Parts {
            pointers: vec![(1, b"first"), (0, b"second!"), (2, b"")],
            ..raw(&[7])
        };
        let mut buffers = [[0_u8; 0x40]; 2];
        let buffers = buffers
            .each_mut()
            .map(|buffer| (&raw mut buffer[..]).cast_const());
        let single = Parts {
            receive_list: ReceiveListCountType::TO_SINGLE_BUFFER,
            entries: vec![buffers[0]],
            ..Parts::default()
        };
        let indexed = Parts {
            receive_list: ReceiveListCountType(ReceiveListCountType::COUNT_OFFSET + 2),
            entries: buffers.to_vec(),
            ..Parts::default()
        };
        let to_message = Parts {
            receive_list: ReceiveListCountType::TO_MESSAGE_BUFFER,
            ..Parts::default()
        };
        let starts = buffers.map(descriptor_address);
        let message = with_message(|message| {
            let words = message.words();
            words.as_ptr().addr() as u64
        });
        // Data starts at multiples of 16 bytes, behind the message or the data before.
        let first = starts[0].next_multiple_of(0x10);
        let after_message = (message + 9 * 4).next_multiple_of(0x10) & ((1 << 39) - 1);
        for (list, addresses) in [
            (single, [first, first + 0x10]),
            (indexed, [starts[1], starts[0]]),
            (to_message, [after_message, after_message + 0x10]),
        ] {
            let (result, _) = serve(&request, &list, move |request| {
                assert_eq!(request.raw, [7]);
                assert_eq!(request.pointers[0].address(), addresses[0]);
                assert_eq!(request.pointers[1].address(), addresses[1]);
                assert_eq!(request.pointers[2], PointerDescriptor::new(0, 0, 2));
                assert_eq!(bytes(addresses[0], 5), b"first");
                assert_eq!(bytes(addresses[1], 7), b"second!");
                Parts::default()
            });
            assert_eq!(result, Ok(()));
        }
    });
}

#[test]
fn buffers_are_visible_until_the_reply() {
    #[repr(align(0x1000))]
    struct Pages([u8; 0x4000]);

    run(|| {
        let mut memory = Box::new(Pages([0x11; 0x4000]));
        let start = memory.0.as_mut_ptr();
        let part = |offset: usize, size| {
            std::ptr::slice_from_raw_parts(start.wrapping_add(offset).cast_const(), size)
        };
        let request = Parts {
            sends: vec![part(0x10, 0x20), part(0, 0)],
            receives: vec![part(0x800, 0x2000)],
            exchanges: vec![part(0x3004, 3)],
            ..Parts::default()
        };
        let (result, _) = serve(&request, &Parts::default(), |request| {
            let [sent, empty, received, exchanged] = request.buffers[..] else {
                panic!("not all buffers arrived")
            };
            assert_eq!(sent.address() % 0x1000, 0x10);
            assert_eq!(bytes(sent.address(), 0x20), [0x11; 0x20]);
            assert_eq!((empty.address(), empty.size()), (0, 0));

            // Whole pages show the old data, and parts of pages do not.
            assert_eq!(received.address() % 0x1000, 0x800);
            let data = bytes(received.address(), 0x2000);
            assert_eq!(data[..0x800], [0; 0x800]);
            assert_eq!(data[0x800..0x1800], [0x11; 0x1000]);
            assert_eq!(data[0x1800..], [0; 0x800]);

            assert_eq!(bytes(exchanged.address(), 3), [0x11; 3]);
            fill(sent, 0xFF);
            fill(received, 0x22);
            fill(exchanged, 0x33);
            Parts::default()
        });
        assert_eq!(result, Ok(()));
        let expected = |index| match index {
            0x800..0x2800 => 0x22,
            0x3004..0x3007 => 0x33,
            _ => 0x11,
        };
        let wrong = (0..0x4000).find(|&index| memory.0[index] != expected(index));
        assert_eq!(wrong, None);
    });
}

#[test]
fn bad_requests_do_not_reach_the_server() {
    run(|| {
        let (server, client) = create_session(false, 0).unwrap();
        let session = client.raw();
        let thread = spawn(44, move || {
            let with_handle = Parts {
                copies: vec![Handle(0x1234)],
                ..Parts::default()
            };
            assert_eq!(send(session, &with_handle), Err(svc::INVALID_HANDLE));
            let with_move = Parts {
                moves: vec![Handle::INVALID],
                ..Parts::default()
            };
            assert_eq!(send(session, &with_move), Err(svc::INVALID_COMBINATION));
            let too_long = MessageCounts {
                raw: 0x3F,
                ..MessageCounts::default()
            };
            with_message(|message| message.set_header(MessageHeader::new(4, false, too_long)));
            assert_eq!(
                // SAFETY: The kernel checks the size.
                unsafe { send_sync_request(session) },
                Err(svc::INVALID_COMBINATION)
            );

            let with_pointer = Parts {
                pointers: vec![(0, b"data")],
                ..Parts::default()
            };
            assert_eq!(send(session, &with_pointer), Err(svc::OUT_OF_RESOURCE));
            assert_eq!(send(session, &raw(&[9])), Ok(()));
        });
        let mut too_small = [0_u8; 2];
        let list = Parts {
            receive_list: ReceiveListCountType::TO_SINGLE_BUFFER,
            entries: vec![&raw mut too_small[..]],
            ..Parts::default()
        };
        // The bad handle and the pointer descriptor are found after they overwrote the receive list.
        // The server never notices the other requests.
        for _ in 0..2 {
            assert_eq!(
                receive_with(&[server.raw()], &list, -1),
                (Err(svc::RECEIVE_LIST_BROKEN), 0)
            );
        }
        assert_eq!(receive(&[server.raw()]), (Ok(()), 0));
        assert_eq!(Arrived::read().raw, [9]);
        assert_eq!(reply(server.raw(), &Parts::default()), DONE);
        join(thread);
        drop((server, client));
        assert_eq!(open_handles(), 1);
    });
}

#[test]
fn a_bad_reply_fails_for_the_client() {
    run(|| {
        let (result, _) = serve(&Parts::default(), &Parts::default(), |_| Parts {
            copies: vec![Handle(0x1234)],
            ..Parts::default()
        });
        assert_eq!(result, Err(svc::INVALID_HANDLE));

        // The moved handles are gone in any case.
        let before = open_handles();
        let (writable, readable) = create_event().unwrap();
        let moves = vec![writable.into_raw(), readable.into_raw()];
        let (result, _) = serve(&Parts::default(), &Parts::default(), |_| Parts {
            moves,
            pointers: vec![(0, b"no room")],
            ..Parts::default()
        });
        assert_eq!(result, Err(svc::OUT_OF_RESOURCE));
        assert_eq!(open_handles(), before);
    });
}

#[test]
fn the_index_tells_what_failed() {
    run(|| {
        let (server, client) = create_session(false, 0).unwrap();
        let (writable, readable) = create_event().unwrap();
        let handles = [readable.raw(), server.raw()];

        assert_eq!(receive_with(&handles, &Parts::default(), 0), DONE);
        assert_eq!(receive_with(&handles, &Parts::default(), 500), DONE);
        assert_eq!(now().as_nanos(), 500);
        for bad in [
            client.raw(),
            writable.raw(),
            Handle(0x1234),
            Handle::INVALID,
        ] {
            assert_eq!(
                receive(&[readable.raw(), bad]),
                (Err(svc::INVALID_HANDLE), -1)
            );
        }
        assert_eq!(receive(&[server.raw(); 65]), (Err(svc::OUT_OF_RANGE), -1));
        // A reply needs a server and a request.
        assert_eq!(
            reply(client.raw(), &Parts::default()),
            (Err(svc::INVALID_HANDLE), -1)
        );
        assert_eq!(
            reply(server.raw(), &Parts::default()),
            (Err(svc::INVALID_STATE), -1)
        );

        cancel_synchronization(Handle::CURRENT_THREAD).unwrap();
        assert_eq!(receive(&handles), (Err(svc::CANCELLED), -1));
        signal_event(writable.raw()).unwrap();
        assert_eq!(receive(&handles), (Ok(()), 0));
        clear_event(readable.raw()).unwrap();

        // The client goes away while the server waits.
        let closer = spawn(50, move || drop(client));
        assert_eq!(receive(&handles), (Err(svc::SESSION_CLOSED), 1));
        assert_eq!(receive(&handles), (Err(svc::SESSION_CLOSED), 1));
        // Waiting without receiving only says that something happened.
        assert_eq!(wait_synchronization(&handles, -1), Ok(1));
        drop(closer);
    });
}

#[test]
fn a_closed_server_ends_all_requests() {
    run(|| {
        let (server, client) = create_session(false, 0).unwrap();
        let session = client.raw();
        let threads = [1, 2].map(|word| {
            spawn(44, move || {
                assert_eq!(send(session, &raw(&[word])), Err(svc::SESSION_CLOSED));
            })
        });
        // One request is in progress and one waits. The session is only signaled again after the
        // reply.
        assert_eq!(receive(&[server.raw()]), (Ok(()), 0));
        assert_eq!(Arrived::read().raw, [1]);
        assert_eq!(receive_with(&[server.raw()], &Parts::default(), 100), DONE);
        drop(server);
        threads.into_iter().for_each(join);
        assert_eq!(send(session, &Parts::default()), Err(svc::SESSION_CLOSED));
        assert_eq!(
            send(Handle(0x1234), &Parts::default()),
            Err(svc::INVALID_HANDLE)
        );
    });
}

#[repr(align(0x1000))]
struct Page([AtomicU32; 0x400]);

impl Page {
    const SIZE: usize = 0x1000;

    fn new() -> &'static Self {
        Box::leak(Box::new(Self([const { AtomicU32::new(0) }; 0x400])))
    }

    fn message(&self) -> MessageBuffer<'_> {
        MessageBuffer::new(&self.0)
    }

    fn address(&self) -> *mut u8 {
        self.0.as_ptr().cast_mut().cast()
    }
}

#[test]
fn asynchronous_requests_signal_an_event() {
    fn send(page: &'static Page, session: Handle) -> Result<OwnedHandle> {
        // SAFETY: The page lives forever.
        unsafe { send_async_request_with_user_buffer(page.address(), Page::SIZE, session) }
    }

    run(|| {
        let (server, client) = create_session(false, 0).unwrap();
        let pages = [(); 3].map(|()| Page::new());
        let [first, second, third] = pages.map(|page| {
            raw(&[8]).write_to(page.message());
            send(page, client.raw()).unwrap()
        });
        assert_eq!(receive(&[server.raw()]), (Ok(()), 0));
        assert_eq!(reply(server.raw(), &raw(&[5])), DONE);
        wait_synchronization_single(first.raw(), 0).unwrap();
        pages[0].message().async_result().unwrap();
        assert_eq!(Arrived::read_from(pages[0].message()).raw, [5]);
        assert_eq!(
            wait_synchronization_single(second.raw(), 0),
            Err(svc::TIMED_OUT)
        );

        // Closing the client ends the request that waits. The server still has to answer the
        // other one, and learns that nobody waits for it.
        assert_eq!(receive(&[server.raw()]), (Ok(()), 0));
        drop(client);
        wait_synchronization_single(third.raw(), 0).unwrap();
        assert_eq!(pages[2].message().async_result(), Err(svc::SESSION_CLOSED));
        assert_eq!(
            wait_synchronization_single(second.raw(), 0),
            Err(svc::TIMED_OUT)
        );
        assert_eq!(
            reply(server.raw(), &raw(&[6])),
            (Err(svc::SESSION_CLOSED), -1)
        );
        wait_synchronization_single(second.raw(), 0).unwrap();
        assert_eq!(pages[1].message().async_result(), Err(svc::SESSION_CLOSED));

        let (_, client) = create_session(false, 0).unwrap();
        assert_eq!(
            send(pages[0], client.raw()).unwrap_err(),
            svc::SESSION_CLOSED
        );
    });
}

#[test]
fn messages_can_be_in_user_memory() {
    run(|| {
        let (server, client) = create_session(false, 0).unwrap();
        let session = client.raw();
        let thread = spawn(44, move || {
            let page = Page::new();
            let send = |words: &[u32]| {
                raw(words).write_to(page.message());
                // SAFETY: Nothing else uses the page.
                let buffer = unsafe { std::slice::from_raw_parts_mut(page.address(), Page::SIZE) };
                assert_eq!(
                    // SAFETY: The message is valid.
                    unsafe { send_sync_request_with_user_buffer(&mut buffer[..8], session) },
                    Err(svc::INVALID_SIZE)
                );
                assert_eq!(
                    // SAFETY: The message is valid.
                    unsafe { send_sync_request_with_user_buffer(&mut buffer[4..], session) },
                    Err(svc::INVALID_ADDRESS)
                );
                // SAFETY: The message is valid.
                unsafe { send_sync_request_with_user_buffer(buffer, session) }
            };
            // The server uses the small buffer first, for 100 nanoseconds.
            assert_eq!(send(&[3; 500]), Err(svc::MESSAGE_TOO_LARGE));
            sleep_thread(200);
            assert_eq!(send(&[3; 500]), Ok(()));
            assert_eq!(Arrived::read_from(page.message()).raw, [4; 600]);
        });
        assert_eq!(receive_with(&[server.raw()], &Parts::default(), 100), DONE);

        let page = Page::new();
        // SAFETY: Nothing else uses the page.
        let buffer = unsafe { std::slice::from_raw_parts_mut(page.address(), Page::SIZE) };
        let handles = [server.raw()];
        // SAFETY: The buffer has an empty message.
        let result =
            unsafe { reply_and_receive_with_user_buffer(buffer, &handles, Handle::INVALID, -1) };
        assert_eq!(result, (Ok(()), 0));
        assert_eq!(Arrived::read_from(page.message()).raw, [3; 500]);
        raw(&[4; 600]).write_to(page.message());
        // SAFETY: See above.
        let result = unsafe { reply_and_receive_with_user_buffer(buffer, &[], handles[0], 0) };
        assert_eq!(result, DONE);
        join(thread);
    });
}

#[test]
fn ports_limit_their_sessions() {
    run(|| {
        assert_eq!(create_port(0, false, None).unwrap_err(), svc::OUT_OF_RANGE);
        let (server, client) = create_port(2, false, None).unwrap();
        assert_eq!(accept_session(server.raw()).unwrap_err(), svc::NOT_FOUND);
        assert_eq!(
            wait_synchronization(&[server.raw(), client.raw()], 0),
            Ok(1)
        );

        let first = connect_to_port(client.raw()).unwrap();
        let second = connect_to_port(client.raw()).unwrap();
        assert_eq!(
            connect_to_port(client.raw()).unwrap_err(),
            svc::OUT_OF_SESSIONS
        );
        assert_eq!(
            wait_synchronization(&[client.raw(), server.raw()], 0),
            Ok(1)
        );

        // A session counts until both of its ends are closed.
        let accepted = accept_session(server.raw()).unwrap();
        drop(first);
        assert_eq!(
            connect_to_port(client.raw()).unwrap_err(),
            svc::OUT_OF_SESSIONS
        );
        assert_eq!(receive(&[accepted.raw()]), (Err(svc::SESSION_CLOSED), 0));
        drop(accepted);
        let third = connect_to_port(client.raw()).unwrap();

        // Sessions that nobody accepted end with the port.
        drop(server);
        for session in [&second, &third] {
            assert_eq!(send(session.raw(), &raw(&[])), Err(svc::SESSION_CLOSED));
        }
        drop((second, third));
        assert_eq!(connect_to_port(client.raw()).unwrap_err(), svc::PORT_CLOSED);
        drop(client);
        assert_eq!(open_handles(), 1);
    });
}

#[test]
fn ports_have_names() {
    run(|| {
        assert_eq!(connect_to_named_port(c"test:").unwrap_err(), svc::NOT_FOUND);
        assert_eq!(
            connect_to_named_port(c"twelve chars").unwrap_err(),
            svc::OUT_OF_RANGE
        );
        let port = manage_named_port(c"test:", 1).unwrap().unwrap();
        assert_eq!(
            manage_named_port(c"test:", 1).unwrap_err(),
            svc::INVALID_STATE
        );

        let client = connect_to_named_port(c"test:").unwrap();
        let server = accept_session(port.raw()).unwrap();
        let session = client.raw();
        let thread = spawn(44, move || send(session, &raw(&[1])).unwrap());
        assert_eq!(receive(&[port.raw(), server.raw()]), (Ok(()), 1));
        assert_eq!(reply(server.raw(), &raw(&[])), DONE);
        join(thread);

        assert_eq!(manage_named_port(c"test:", 0), Ok(None));
        assert_eq!(manage_named_port(c"test:", 0), Err(svc::NOT_FOUND));
        assert_eq!(connect_to_named_port(c"test:").unwrap_err(), svc::NOT_FOUND);
    });
}

#[test]
fn one_server_handles_many_clients_in_any_order() {
    for seed in 0..50 {
        run_shuffled(seed, || {
            const CLIENTS: usize = 3;
            const REQUESTS: u32 = 5;
            let port = manage_named_port(c"sum", CLIENTS as i32).unwrap().unwrap();
            let clients = [(); CLIENTS].map(|()| {
                spawn(44, || {
                    let session = connect_to_named_port(c"sum").unwrap();
                    for number in 1..=REQUESTS {
                        assert_eq!(send(session.raw(), &raw(&[number])), Ok(()));
                        assert_eq!(Arrived::read().raw, [number * (number + 1) / 2]);
                    }
                })
            });
            let mut handles = vec![port.raw()];
            let mut sums = vec![0];
            let mut target = Handle::INVALID;
            let mut closed = 0;
            while closed < CLIENTS {
                // SAFETY: The messages have no buffers.
                let (result, index) = unsafe { reply_and_receive(&handles, target, -1) };
                target = Handle::INVALID;
                match (result, index as usize) {
                    (Ok(()), 0) => {
                        handles.push(accept_session(port.raw()).unwrap().into_raw());
                        sums.push(0);
                    }
                    (Ok(()), index) => {
                        sums[index] += Arrived::read().raw[0];
                        raw(&[sums[index]]).write();
                        target = handles[index];
                    }
                    (Err(svc::SESSION_CLOSED), index) => {
                        // SAFETY: Nothing uses the handle any more.
                        unsafe { close_handle(handles.remove(index)) }.unwrap();
                        sums.remove(index);
                        closed += 1;
                    }
                    (Err(error), index) => panic!("{error:?} at {index}"),
                }
            }
            clients.into_iter().for_each(join);
        });
    }
}

/// Returns an address for mappings that every host can use.
fn free_address(index: usize) -> *mut u8 {
    let start = info(InfoType::ASLR_REGION_ADDRESS, Handle::CURRENT_PROCESS, 0).unwrap();
    std::ptr::with_exposed_provenance_mut(start as usize + (index + 1) * 0x1_0000)
}

#[test]
fn shared_memory_is_shared() {
    const SIZE: usize = 0x2000;

    run(|| {
        let read_write = MemoryPermission::READ_WRITE;
        let memory = create_shared_memory(SIZE, read_write, MemoryPermission::READ).unwrap();
        let [first, second] = [0, 1].map(free_address);
        let map = |address, size, permission| {
            // SAFETY: Only this test maps memory here.
            unsafe { map_shared_memory(memory.raw(), address, size, permission) }
        };
        assert_eq!(map(first, 0x1000, read_write), Err(svc::INVALID_SIZE));
        assert_eq!(
            map(first, SIZE, MemoryPermission::NONE),
            Err(svc::INVALID_NEW_MEMORY_PERMISSION)
        );
        assert_eq!(
            map(std::ptr::without_provenance_mut(0x1000), SIZE, read_write),
            Err(svc::INVALID_MEMORY_REGION)
        );
        map(first, SIZE, read_write).unwrap();
        map(second, SIZE, MemoryPermission::READ).unwrap();
        assert_eq!(
            map(first, SIZE, read_write),
            Err(svc::INVALID_CURRENT_MEMORY)
        );

        let (info, _) = query_memory(first.addr() + 0x1000).unwrap();
        assert_eq!((info.state, info.size), (MemoryState::SHARED, SIZE as u64));

        // SAFETY: Both mappings have this offset, and atomics can be shared.
        let [written, seen] = [first, second]
            .map(|start| unsafe { &*start.wrapping_add(0x1FFC).cast::<AtomicU32>() });
        written.store(5, Relaxed);
        assert_eq!(seen.load(Relaxed), 5);

        // The mappings stay when the handle is closed, but only a handle can end them.
        let unmap = |address| {
            // SAFETY: Nothing uses the mapping any more.
            unsafe { unmap_shared_memory(memory.raw(), address, SIZE) }
        };
        unmap(first).unwrap();
        assert_eq!(unmap(first), Err(svc::INVALID_CURRENT_MEMORY));
        assert_eq!(seen.load(Relaxed), 5);
        unmap(second).unwrap();
        assert_eq!(
            query_memory(first.addr()).unwrap().0.state,
            MemoryState::FREE
        );
    });
}

#[test]
fn transfer_memory_goes_to_one_other_place() {
    run(|| {
        let page = Page::new();
        page.0[3].store(7, Relaxed);
        let create = |permission| {
            // SAFETY: The page lives forever, and nothing else uses it.
            unsafe { create_transfer_memory(page.address(), Page::SIZE, permission) }
        };
        let none = MemoryPermission::NONE;
        let memory = create(none).unwrap();
        assert_eq!(create(none).unwrap_err(), svc::INVALID_CURRENT_MEMORY);
        assert_eq!(
            create(MemoryPermission::EXECUTE).unwrap_err(),
            svc::INVALID_NEW_MEMORY_PERMISSION
        );

        let [address, other] = [0, 1].map(free_address);
        let map = |address, permission| {
            // SAFETY: Only this test maps memory here.
            unsafe { map_transfer_memory(memory.raw(), address, Page::SIZE, permission) }
        };
        assert_eq!(
            map(address, MemoryPermission::READ),
            Err(svc::INVALID_STATE)
        );
        map(address, none).unwrap();
        assert_eq!(map(other, none), Err(svc::INVALID_STATE));
        let (info, _) = query_memory(address.addr()).unwrap();
        assert_eq!(info.state, MemoryState::TRANSFERED);

        // SAFETY: The mapping has this offset.
        let word = unsafe { &*address.cast::<AtomicU32>().wrapping_add(3) };
        assert_eq!(word.swap(8, Relaxed), 7);
        // SAFETY: Nothing uses the mapping any more.
        unsafe { unmap_transfer_memory(memory.raw(), address, Page::SIZE) }.unwrap();
        assert_eq!(page.0[3].load(Relaxed), 8);

        // The owner can use the memory again when the handle is closed.
        drop(memory);
        drop(create(MemoryPermission::READ).unwrap());
    });
}
