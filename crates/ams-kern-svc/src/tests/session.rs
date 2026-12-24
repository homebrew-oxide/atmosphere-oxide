// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern::light_session::{LightClientSession, LightServerSession, REPLY_FLAG};
use ams_kern::port::{ClientPort, ServerPort};
use ams_kern::session::{ClientSession, ServerSession};
use ams_kern_arch::user;
use ams_kern_base::thread as control;
use ams_kern_core::address::ProcessAddress;
use ams_results::svc;
use ams_svc::SvcId;

use super::memory::{FREE, LAST_PAGE, PAGE, new_heap};
use super::*;

const LIST: u64 = 0x60A0_0000;
const FOREVER: u64 = u64::MAX;
const TAG: u32 = 4;

/// Runs a process that has a page for lists of handles and names.
fn run(main: impl Fn() + Send + Sync + 'static) {
    let kernel = Kernel::new();
    user::simulated::map(LIST, 1);
    kernel.run(BITS_64, move || {
        main();
        slab::destroy_closed();
    });
    user::simulated::unmap(LIST, 1);
}

fn has<T: ams_kern::object::FromObject>(handle: u64) -> bool {
    current::process().get::<T>(Handle(handle as u32)).is_ok()
}

fn new_session(is_light: bool) -> (u64, u64) {
    let arguments = [0, 0, is_light.into(), 0];
    let [server, client, ..] = call(SvcId::CreateSession, &arguments).unwrap();
    (server, client)
}

fn new_port(max_sessions: u64, is_light: bool) -> (u64, u64) {
    let arguments = [0, 0, max_sessions, is_light.into(), 0];
    let [server, client, ..] = call(SvcId::CreatePort, &arguments).unwrap();
    (server, client)
}

/// Takes all handles that are left, and calls `run` without them and then with one.
fn without_handles(run: impl Fn(usize)) {
    let mut handles = std::iter::from_fn(|| {
        let object = KernelObject::Process(current::process().clone());
        current::process().add_handle(object).ok()
    })
    .collect::<Vec<_>>();
    for free in 0..2 {
        run(free);
        close(handles.pop().unwrap().0.into());
    }
    for handle in handles {
        close(handle.0.into());
    }
}

fn num_handles() -> usize {
    current::process().handle_counts().0
}

/// Writes a list of handles for the current process.
fn write_list(handles: &[u64]) {
    for (index, &handle) in (0..).zip(handles) {
        let address = ProcessAddress::new(LIST + 4 * index);
        user::write(address, &(handle as u32)).unwrap();
    }
}

fn write_name(name: &[u8]) {
    user::write_bytes(ProcessAddress::new(LIST), name).unwrap();
}

/// Writes a message with one word for the current thread.
fn write_message(word: u32) {
    let message = control::current().user_region().unwrap().message_buffer();
    message.write(0, &[TAG, 1, word]);
}

fn read_message() -> u32 {
    let message = control::current().user_region().unwrap().message_buffer();
    let mut words = [0; 3];
    message.read(0, &mut words);
    // The other bits are about where a reply can go.
    assert_eq!([words[0], words[1] & 0x3FF], [TAG, 1]);
    words[2]
}

fn write_buffer(address: u64, word: u32) {
    user::write(ProcessAddress::new(address), &[TAG, 0x400 | 1, word]).unwrap();
}

fn read_buffer(address: u64) -> u32 {
    let words: [u32; 3] = user::read(ProcessAddress::new(address)).unwrap();
    assert_eq!(words[0], TAG);
    words[2]
}

#[test]
fn sessions_have_two_ends() {
    run(|| {
        let (server, client) = new_session(false);
        assert!(has::<KRef<ServerSession>>(server) && has::<KRef<ClientSession>>(client));
        close(server);
        close(client);
        let (server, client) = new_session(true);
        assert!(has::<KRef<LightServerSession>>(server));
        assert!(has::<KRef<LightClientSession>>(client));
        close(server);
        close(client);
        without_handles(|free| {
            for is_light in [0, 1] {
                let result = call(SvcId::CreateSession, &[0, 0, is_light, 0]);
                assert_eq!(result, Err(svc::OUT_OF_HANDLES), "{free}");
                slab::destroy_closed();
            }
        });
    });
}

#[test]
fn sessions_have_a_limit() {
    run(|| {
        let limit = current::process().resource_limit().clone();
        limit.set_limit(Resource::Sessions, 1).unwrap();
        let (server, client) = new_session(false);
        assert_errors(
            SvcId::CreateSession,
            &[
                (&[0, 0, 0, 0], svc::LIMIT_REACHED),
                (&[0, 0, 1, 0], svc::LIMIT_REACHED),
            ],
        );
        close(server);
        close(client);
    });
}

#[test]
fn ports_create_sessions() {
    run(|| {
        assert_errors(
            SvcId::CreatePort,
            &[
                (&[0, 0, 0, 0, 0], svc::OUT_OF_RANGE),
                (&[0, 0, u64::MAX, 0, 0], svc::OUT_OF_RANGE),
                (&[0, 0, 0x8000_0000, 1, 0], svc::OUT_OF_RANGE),
            ],
        );
        for is_light in [false, true] {
            let (server_port, client_port) = new_port(1, is_light);
            assert!(has::<KRef<ServerPort>>(server_port));
            assert!(has::<KRef<ClientPort>>(client_port));
            assert_errors(
                SvcId::AcceptSession,
                &[
                    (&[0, BAD_HANDLE], svc::INVALID_HANDLE),
                    (&[0, client_port], svc::INVALID_HANDLE),
                    (&[0, server_port], svc::NOT_FOUND),
                ],
            );
            assert_errors(
                SvcId::ConnectToPort,
                &[
                    (&[0, BAD_HANDLE], svc::INVALID_HANDLE),
                    (&[0, server_port], svc::INVALID_HANDLE),
                ],
            );
            let [client, ..] = call(SvcId::ConnectToPort, &[0, client_port]).unwrap();
            assert_eq!(has::<KRef<LightClientSession>>(client), is_light);
            let handles = num_handles();
            let result = call(SvcId::ConnectToPort, &[0, client_port]);
            assert_eq!(result, Err(svc::OUT_OF_SESSIONS));
            assert_eq!(num_handles(), handles);
            // A session is not lost if there is no handle for it.
            without_handles(|free| {
                if free == 0 {
                    let result = call(SvcId::AcceptSession, &[0, server_port]);
                    assert_eq!(result, Err(svc::OUT_OF_HANDLES));
                    let result = call(SvcId::ConnectToPort, &[0, client_port]);
                    assert_eq!(result, Err(svc::OUT_OF_HANDLES));
                }
            });
            let [server, ..] = call(SvcId::AcceptSession, &[0, server_port]).unwrap();
            assert_eq!(has::<KRef<LightServerSession>>(server), is_light);
            for handle in [server, client, server_port, client_port] {
                close(handle);
            }
            slab::destroy_closed();
        }
        without_handles(|_| {
            let result = call(SvcId::CreatePort, &[0, 0, 1, 0, 0]);
            assert_eq!(result, Err(svc::OUT_OF_HANDLES));
            slab::destroy_closed();
        });
    });
}

#[test]
fn ports_have_names() {
    run(|| {
        let manage = SvcId::ManageNamedPort;
        let connect = SvcId::ConnectToNamedPort;
        write_name(b"0123456789ab\0");
        assert_errors(
            manage,
            &[
                (&[0, TOO_HIGH, u64::MAX], svc::INVALID_POINTER),
                (&[0, UNMAPPED, u64::MAX], svc::INVALID_POINTER),
                (&[0, LIST, u64::MAX], svc::OUT_OF_RANGE),
                (&[0, LIST, 1], svc::OUT_OF_RANGE),
                (&[0, LIST, 0], svc::OUT_OF_RANGE),
            ],
        );
        assert_errors(
            connect,
            &[
                (&[0, TOO_HIGH], svc::INVALID_POINTER),
                (&[0, UNMAPPED], svc::INVALID_POINTER),
                (&[0, LIST], svc::OUT_OF_RANGE),
            ],
        );
        write_name(b"0123456789a\0");
        assert_errors(manage, &[(&[0, LIST, 0], svc::NOT_FOUND)]);
        assert_errors(connect, &[(&[0, LIST], svc::NOT_FOUND)]);

        let handles = num_handles();
        let [port, ..] = call(manage, &[0, LIST, 2]).unwrap();
        assert!(has::<KRef<ServerPort>>(port));
        assert_errors(
            manage,
            &[
                (&[0, LIST, 1], svc::INVALID_STATE),
                (&[0, LIST, 0], svc::INVALID_STATE),
            ],
        );
        slab::destroy_closed();
        assert_eq!(num_handles(), handles + 1);
        let [client, ..] = call(connect, &[0, LIST]).unwrap();
        assert!(has::<KRef<ClientSession>>(client));
        close(client);
        close(port);
        slab::destroy_closed();
        assert_eq!(call(manage, &[0, LIST, 0]).unwrap()[0], 0);
        assert_errors(connect, &[(&[0, LIST], svc::NOT_FOUND)]);
    });
}

#[test]
fn a_server_answers_and_waits() {
    run(|| {
        let id = SvcId::ReplyAndReceive;
        let (server, client) = new_session(false);
        let server_thread = new_thread(43, server, move |server| {
            write_list(&[server]);
            assert_eq!(call(id, &[0, LIST, 1, 0, FOREVER]).unwrap()[0], 0);
            assert_eq!(read_message(), 100);
            write_message(200);
            assert_eq!(call(id, &[0, LIST, 1, server, FOREVER]).unwrap()[0], 0);
            assert_eq!(read_message(), 101);
            write_message(201);
            // The last reply arrives, and then the client is gone.
            let arguments = [0, LIST, 1, server, FOREVER, 0, 0, 0];
            let registers = supervisor_call(id as u8, arguments);
            let closed = u64::from(svc::SESSION_CLOSED.raw());
            assert_eq!(registers[..2], [closed, 0]);
        });
        start(server_thread);
        let send = SvcId::SendSyncRequest;
        assert_errors(
            send,
            &[
                (&[BAD_HANDLE], svc::INVALID_HANDLE),
                (&[server], svc::INVALID_HANDLE),
                (&[THIS_PROCESS], svc::INVALID_HANDLE),
            ],
        );
        for word in [100, 101] {
            write_message(word);
            call(send, &[client]).unwrap();
            assert_eq!(read_message(), word + 100);
        }
        close(client);
        join(server_thread);
        close(server);
    });
}

#[test]
fn servers_check_their_arguments_in_order() {
    run(|| {
        let id = SvcId::ReplyAndReceive;
        let (server, client) = new_session(false);
        let (light_server, light_client) = new_session(true);
        write_list(&[server, client]);
        let index_after = |arguments: [u64; 4], error: Error| {
            let [list, count, target, timeout] = arguments;
            let registers = supervisor_call(id as u8, [0, list, count, target, timeout, 0, 0, 0]);
            assert_eq!(registers[0], error.raw().into(), "{arguments:x?}");
            registers[1] as u32 as i32
        };
        let bad = BAD_HANDLE;
        for (arguments, error, index) in [
            ([TOO_HIGH, 65, bad, 0], svc::OUT_OF_RANGE, 0),
            ([TOO_HIGH, u64::MAX, bad, 0], svc::OUT_OF_RANGE, 0),
            ([TOO_HIGH, 64, bad, 0], svc::INVALID_POINTER, 0),
            ([UNMAPPED, 1, bad, 0], svc::INVALID_POINTER, 0),
            // Nobody can wait for the end of a client.
            ([LIST, 2, bad, 0], svc::INVALID_HANDLE, 0),
            ([LIST, 1, bad, 0], svc::INVALID_HANDLE, 0),
            ([LIST, 1, client, 0], svc::INVALID_HANDLE, 0),
            ([LIST, 1, light_server, 0], svc::INVALID_HANDLE, 0),
            // There is no request to answer.
            ([LIST, 1, server, 0], svc::INVALID_STATE, -1),
            ([LIST, 1, 0, 0], svc::TIMED_OUT, 0),
            ([LIST, 0, 0, 1000], svc::TIMED_OUT, 0),
        ] {
            assert_eq!(index_after(arguments, error), index, "{arguments:x?}");
        }
        for handle in [server, client, light_server, light_client] {
            close(handle);
        }
    });
}

#[test]
fn servers_also_wait_for_events() {
    run(|| {
        let id = SvcId::ReplyAndReceive;
        let (server, client) = new_session(false);
        let (write, read) = new_event();
        write_list(&[server, read]);
        call(SvcId::SignalEvent, &[write]).unwrap();
        assert_eq!(call(id, &[0, LIST, 2, 0, FOREVER]).unwrap()[0], 1);
        for handle in [server, client, write, read] {
            close(handle);
        }
    });
}

#[test]
fn messages_can_be_in_a_buffer() {
    run(|| {
        let receive = SvcId::ReplyAndReceiveWithUserBuffer;
        let send = SvcId::SendSyncRequestWithUserBuffer;
        let heap = new_heap();
        let (server, client) = new_session(false);
        write_list(&[server]);
        assert_errors(
            send,
            &[
                (&[heap + 1, 0, BAD_HANDLE], svc::INVALID_ADDRESS),
                (&[heap, 0, BAD_HANDLE], svc::INVALID_SIZE),
                (&[heap, PAGE + 1, BAD_HANDLE], svc::INVALID_SIZE),
                (&[LAST_PAGE, PAGE, BAD_HANDLE], svc::INVALID_CURRENT_MEMORY),
                (&[TOO_HIGH, PAGE, BAD_HANDLE], svc::INVALID_CURRENT_MEMORY),
                (&[FREE, PAGE, BAD_HANDLE], svc::INVALID_CURRENT_MEMORY),
                (&[heap, PAGE, BAD_HANDLE], svc::INVALID_HANDLE),
                (&[heap, PAGE, server], svc::INVALID_HANDLE),
            ],
        );
        assert_errors(
            receive,
            &[
                (&[0, heap + 1, 0, LIST, 65, 0, 0], svc::INVALID_ADDRESS),
                (&[0, heap, 0, LIST, 65, 0, 0], svc::INVALID_SIZE),
                (&[0, heap, 1, LIST, 65, 0, 0], svc::INVALID_SIZE),
                (
                    &[0, LAST_PAGE, PAGE, LIST, 65, 0, 0],
                    svc::INVALID_CURRENT_MEMORY,
                ),
                (
                    &[0, FREE, PAGE, LIST, 65, 0, 0],
                    svc::INVALID_CURRENT_MEMORY,
                ),
                (&[0, heap, PAGE, LIST, 65, 0, 0], svc::OUT_OF_RANGE),
                (&[0, heap, PAGE, LIST, 1, client, 0], svc::INVALID_HANDLE),
                (&[0, heap, PAGE, LIST, 1, 0, 0], svc::TIMED_OUT),
            ],
        );
        // All errors have unlocked the buffer.
        write_buffer(heap, 0);

        let server_thread = new_thread(43, server, move |server| {
            let buffer = heap + PAGE;
            write_buffer(buffer, 0);
            let first = [0, buffer, PAGE, LIST, 1, 0, FOREVER];
            assert_eq!(call(receive, &first).unwrap()[0], 0);
            assert_eq!(read_buffer(buffer), 7);
            write_buffer(buffer, 8);
            let next = [0, buffer, PAGE, LIST, 1, server, FOREVER];
            assert_eq!(call(receive, &next), Err(svc::SESSION_CLOSED));
        });
        start(server_thread);
        write_buffer(heap, 7);
        call(send, &[heap, PAGE, client]).unwrap();
        assert_eq!(read_buffer(heap), 8);
        close(client);
        join(server_thread);
        close(server);
    });
}

#[test]
fn an_event_tells_about_the_reply() {
    run(|| {
        let id = SvcId::SendAsyncRequestWithUserBuffer;
        let receive = SvcId::ReplyAndReceive;
        let heap = new_heap();
        let (server, client) = new_session(false);
        assert_errors(
            id,
            &[
                (&[0, heap + 1, 0, BAD_HANDLE], svc::INVALID_ADDRESS),
                (&[0, heap, 0, BAD_HANDLE], svc::INVALID_SIZE),
                (
                    &[0, LAST_PAGE, PAGE, BAD_HANDLE],
                    svc::INVALID_CURRENT_MEMORY,
                ),
                (&[0, FREE, PAGE, BAD_HANDLE], svc::INVALID_CURRENT_MEMORY),
                (&[0, heap, PAGE, BAD_HANDLE], svc::INVALID_HANDLE),
                (&[0, heap, PAGE, server], svc::INVALID_HANDLE),
            ],
        );
        let handles = num_handles();
        without_handles(|free| {
            if free == 0 {
                let result = call(id, &[0, heap, PAGE, client]);
                assert_eq!(result, Err(svc::OUT_OF_HANDLES));
            }
        });
        assert_eq!(num_handles(), handles);

        write_buffer(heap, 7);
        let [event, ..] = call(id, &[0, heap, PAGE, client]).unwrap();
        // The process cannot change the message anymore.
        assert!(user::write(ProcessAddress::new(heap), &0_u32).is_err());
        write_list(&[event]);
        let poll = call(SvcId::WaitSynchronization, &[0, LIST, 1, 0]);
        assert_eq!(poll, Err(svc::TIMED_OUT));
        write_list(&[server]);
        call(receive, &[0, LIST, 1, 0, 0]).unwrap();
        assert_eq!(read_message(), 7);
        write_message(8);
        let result = call(receive, &[0, LIST, 1, server, 0]);
        assert_eq!(result, Err(svc::TIMED_OUT));
        write_list(&[event]);
        call(SvcId::WaitSynchronization, &[0, LIST, 1, 0]).unwrap();
        assert_eq!(read_buffer(heap), 8);

        close(server);
        slab::destroy_closed();
        let handles = num_handles();
        let result = call(id, &[0, heap, PAGE, client]);
        assert_eq!(result, Err(svc::SESSION_CLOSED));
        assert_eq!(num_handles(), handles);
        write_buffer(heap, 9);
        close(event);
        close(client);
    });
}

#[test]
fn light_messages_are_in_registers() {
    run(|| {
        let send = SvcId::SendSyncRequestLight as u8;
        let receive = SvcId::ReplyAndReceiveLight as u8;
        let (server, client) = new_session(true);
        let (other_server, other_client) = new_session(false);
        let bad = u64::from(svc::INVALID_HANDLE.raw());
        for (call, handles) in [
            (send, [BAD_HANDLE, server, other_client]),
            (receive, [BAD_HANDLE, client, other_server]),
        ] {
            for handle in handles {
                let registers = supervisor_call(call, [handle, 1, 2, 3, 4, 5, 6, 7]);
                assert_eq!(registers, [bad, 1, 2, 3, 4, 5, 6, 7]);
            }
        }
        let reply = u64::from(REPLY_FLAG);
        // Nobody has asked anything yet.
        let registers = supervisor_call(receive, [server, reply, 0, 0, 0, 0, 0, 0]);
        assert_eq!(registers[0], svc::INVALID_STATE.raw().into());

        let server_thread = new_thread(43, server, move |server| {
            let request = supervisor_call(receive, [server, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(request, [0, 1, 2, 3, 4, 5, 6, 0xFFFF_FFFF]);
            let answer = [server, reply | 9, 8, 7, 6, 5, 4, 3];
            let closed = supervisor_call(receive, answer);
            assert_eq!(closed[0], svc::SESSION_CLOSED.raw().into());
        });
        start(server_thread);
        // Only the lower half of a register counts.
        let registers = supervisor_call(send, [client, 1, 2, 3, 4, 5, 6, u64::MAX]);
        assert_eq!(registers, [0, reply | 9, 8, 7, 6, 5, 4, 3]);
        close(client);
        join(server_thread);
        for handle in [server, other_server, other_client] {
            close(handle);
        }
    });
}
