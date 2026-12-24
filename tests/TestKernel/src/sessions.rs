// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Messages between a client and a server in the same process.

use core::ffi::CStr;
use core::slice;

use ams_results::{Result, svc};
use ams_svc_user::ipc::{
    MapAliasAttribute, MapAliasDescriptor, MessageBuffer, MessageCounts, MessageHeader,
    MessageLayout, PointerDescriptor, ReceiveListCountType, ReceiveListEntry, SpecialHeader,
};
use ams_svc_user::{
    Handle, OwnedHandle, WAIT_INFINITE, accept_session, close_handle, connect_to_named_port,
    create_event, create_session, manage_named_port, process_id, query_memory, reply_and_receive,
    reply_and_receive_light, reset_signal, send_sync_request, send_sync_request_light,
    signal_event, wait_synchronization_single, with_thread_local_region,
};
use ams_test_harness::{case, check};

use crate::util::{Heap, PRIORITY, Thread};

const TEXT: &[u8] = b"hello";

/// Runs `f` with the message of the current thread.
fn with_message<R>(f: impl FnOnce(MessageBuffer<'_>) -> R) -> R {
    with_thread_local_region(|region| f(MessageBuffer::new(&region.message_buffer)))
}

/// Sends a text, an event and two buffers, and returns the process and the number in the answer.
#[allow(unsafe_code)]
fn request(
    client: Handle,
    event: Handle,
    from: &[u8],
    to: &mut [u8],
    number: u32,
) -> Result<(u64, u32)> {
    with_message(|message| {
        let counts = MessageCounts {
            pointers: 1,
            sends: 1,
            receives: 1,
            raw: 1,
            ..Default::default()
        };
        message.set_header(MessageHeader::new(4, true, counts));
        let buffer = |address: usize, size: usize| {
            MapAliasDescriptor::new(address as u64, size as u64, MapAliasAttribute::IPC)
        };
        let mut index = message.set_special_header(SpecialHeader::new(true, 1, 0));
        index = message.set_u64(index, 0);
        index = message.set_handle(index, event);
        let text = TEXT.as_ptr().expose_provenance() as u64;
        index = message.set(index, PointerDescriptor::new(text, TEXT.len(), 0));
        index = message.set(index, buffer(from.as_ptr().expose_provenance(), from.len()));
        index = message.set(index, buffer(to.as_mut_ptr().expose_provenance(), to.len()));
        message.set_u32(index, number);
    });
    // SAFETY: The server reads and writes the buffers only until it answers, and both are borrowed
    // here.
    unsafe { send_sync_request(client) }?;
    Ok(with_message(|message| {
        (message.get_u64(2), message.get_u32(4))
    }))
}

/// Reads a request from [`request`] and writes the answer into the same message.
#[allow(unsafe_code)]
fn answer(message: MessageBuffer<'_>) {
    let header = message.header();
    let layout = MessageLayout::new(header, message.special_header(header));
    let client = message.get_u64(layout.special_data());
    let event = message.handle(layout.special_data() + 2);
    let text: PointerDescriptor = message.get(layout.pointer_descriptors());
    let from: MapAliasDescriptor = message.get(layout.map_alias_descriptors());
    let to: MapAliasDescriptor = message.get(layout.map_alias_descriptors() + 3);
    let number = message.get_u32(layout.raw_data());

    check!(signal_event(event).is_ok());
    // SAFETY: The kernel has made the handle for this thread.
    check!(unsafe { close_handle(event) }.is_ok());
    let address = |address: u64| core::ptr::with_exposed_provenance_mut::<u8>(address as usize);
    // SAFETY: The kernel has put the text into the buffer of this thread.
    let text = unsafe { slice::from_raw_parts(address(text.address()), text.size()) };
    // SAFETY: The kernel has mapped this until the answer, and the client does not change it.
    let from = unsafe { slice::from_raw_parts(address(from.address()), from.size() as usize) };
    // SAFETY: As above, and the client does not read it.
    let to = unsafe { slice::from_raw_parts_mut(address(to.address()), to.size() as usize) };
    check!(text == TEXT);
    for (to, from) in to.iter_mut().zip(from) {
        *to = from.wrapping_add(number as u8);
    }

    let counts = MessageCounts {
        raw: 3,
        ..Default::default()
    };
    let index = message.set_header(MessageHeader::new(0, false, counts));
    message.set_u32(message.set_u64(index, client), number + 1);
}

/// Answers the requests of a session until its client closes it.
#[allow(unsafe_code)]
fn serve(session: Handle) {
    let mut text = [0_u8; 0x100];
    loop {
        with_message(|message| {
            let counts = MessageCounts {
                receive_list: ReceiveListCountType(3),
                ..Default::default()
            };
            message.set_header(MessageHeader::new(0, false, counts));
            let address = text.as_mut_ptr().expose_provenance() as u64;
            message.set(2, ReceiveListEntry::new(address, text.len()));
        });
        // SAFETY: The kernel only writes into the list, and the buffer in it is not used.
        let received = unsafe { reply_and_receive(&[session], Handle::INVALID, WAIT_INFINITE) };
        if received.0.is_err() {
            check!(received == (Err(svc::SESSION_CLOSED), 0));
            return;
        }
        with_message(answer);
        // SAFETY: The answer has no buffers, and this does not wait for a request.
        let (result, _) = unsafe { reply_and_receive(&[], session, 0) };
        check!(result == Err(svc::TIMED_OUT));
    }
}

fn requests() {
    const HALF: usize = 0x40_0000;
    /// Where the buffers start in a page, and their sizes. The kernel copies the parts of pages at
    /// the ends, and maps the pages between them.
    const BUFFERS: [(usize, usize); 7] = [
        (0, 0x1000),
        (0x123, 0x456),
        (0xFFF, 2),
        (0x10, 0x5000),
        (0x801, 0x2_3456),
        (0x20_0000, 0x10_0000),
        (0x777, 0x11),
    ];

    let own = process_id(Handle::CURRENT_PROCESS);
    let (server, client) = create_session(false, 0).expect("a session");
    let session = server.raw();
    let thread = Thread::start(1, PRIORITY, move || serve(session));
    let (writer, reader) = create_event().expect("an event");
    let mut heap = Heap::new(2 * HALF);
    let address = heap.address().addr();
    let (from, to) = heap.bytes().split_at_mut(HALF);

    for (round, (offset, size)) in BUFFERS.into_iter().enumerate() {
        let from = &mut from[offset..][..size];
        let to = &mut to[offset * 3 % 0x1000..][..size];
        for (index, byte) in from.iter_mut().enumerate() {
            *byte = (index * 7 + round) as u8;
        }
        to.fill(0);
        let number = round as u32 + 40;
        let answer = request(client.raw(), writer.raw(), from, to, number);
        check!(answer == own.map(|own| (own, number + 1)));
        check!(reset_signal(reader.raw()).is_ok());
        let mut bytes = to.iter().zip(from.iter());
        check!(bytes.all(|(&to, &from)| to == from.wrapping_add(number as u8)));
    }
    for _ in 0..2000 {
        let (from, to) = (&from[0x10..0x110], &mut to[0x10..0x110]);
        check!(request(client.raw(), writer.raw(), from, to, 1).is_ok());
    }
    // Nothing of the buffers is locked any more.
    check!(query_memory(address).is_ok_and(|(block, _)| block.size == 2 * HALF as u64));

    drop(client);
    thread.join();
}

fn sessions_without_buffers() {
    /// The highest bit of the first word says that the server answers.
    const IS_REPLY: u32 = 1 << 31;

    let (server, client) = create_session(true, 0).expect("a session");
    let session = server.raw();
    let thread = Thread::start(2, PRIORITY, move || {
        let mut data = [0; 7];
        loop {
            let result = reply_and_receive_light(session, &mut data);
            if result.is_err() {
                check!(result == Err(svc::SESSION_CLOSED));
                return;
            }
            data = data.map(|word| word + 1);
            data[0] |= IS_REPLY;
        }
    });
    for number in 0..100 {
        let mut data = [number, 1, 2, 3, 4, 5, 6];
        check!(send_sync_request_light(client.raw(), &mut data).is_ok());
        check!(data[0] & !IS_REPLY == number + 1);
        check!(data[1..] == [2, 3, 4, 5, 6, 7]);
    }
    drop(client);
    thread.join();
}

fn ports() {
    const NAME: &CStr = c"tk:port";
    let connect = || connect_to_named_port(NAME);
    let is_signaled = |handle: &OwnedHandle| wait_synchronization_single(handle.raw(), 0).is_ok();

    check!(connect().is_err_and(|error| error == svc::NOT_FOUND));
    let port = manage_named_port(NAME, 2)
        .expect("a port")
        .expect("its server side");
    check!(!is_signaled(&port));
    let clients = [connect(), connect()].map(|client| client.expect("a session"));
    check!(connect().is_err_and(|error| error == svc::OUT_OF_SESSIONS));
    check!(is_signaled(&port));
    let servers = [0, 1].map(|_| accept_session(port.raw()).expect("a session"));
    check!(!is_signaled(&port));
    check!(accept_session(port.raw()).is_err_and(|error| error == svc::NOT_FOUND));

    check!(!servers.iter().any(is_signaled));
    drop(clients);
    check!(servers.iter().all(is_signaled));
    drop(servers);
    // The name stays until the server closes its side.
    check!(manage_named_port(NAME, 0).is_err_and(|error| error == svc::INVALID_STATE));
    drop(port);
    check!(manage_named_port(NAME, 0).is_ok());
    check!(connect().is_err());
}

pub fn run() {
    case("Requests carry handles and buffers", requests);
    case("Light sessions carry words", sessions_without_buffers);
    case("Ports make sessions", ports);
}
