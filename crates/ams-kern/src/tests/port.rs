// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::*;
use crate::light_session::{LightClientSession, LightServerSession, REPLY_FLAG};
use crate::names;
use crate::port::{ClientPort, ServerPort};
use crate::session::{ClientSession, ServerSession};

fn is_signaled(key: ams_kern_core::scheduler::SyncKey) -> bool {
    sched::lock().is_signaled(key)
}

/// Runs a thread of a process until its end.
fn run_in_process(kernel: &Kernel, run: impl Fn() + Send + Sync + 'static) {
    kernel.run(move || {
        run_to_end(&new_process(BITS_64, &CALLS, move |_| run()));
    });
}

#[test]
fn ports_limit_their_sessions() {
    let kernel = Kernel::new();
    run_in_process(&kernel, || {
        let process = current::process();
        let limit = process.resource_limit();
        let count = || limit.accounts().current(Resource::Sessions);
        let (server, client): (KRef<ServerPort>, KRef<ClientPort>) =
            Port::create(2, false, 5).unwrap();
        assert!(!is_signaled(server.key()) && is_signaled(client.key()));
        assert!(server.accept().is_none());

        let connect = || match client.connect(limit)? {
            KernelObject::ClientSession(session) => Ok(session),
            other => panic!("{other:?} is no session"),
        };
        let accept = || match server.accept() {
            Some(KernelObject::ServerSession(session)) => session,
            other => panic!("{other:?} is no session"),
        };
        let first: KRef<ClientSession> = connect().unwrap();
        let second = connect().unwrap();
        assert!(is_signaled(server.key()) && !is_signaled(client.key()));
        assert_eq!(connect().err(), Some(svc::OUT_OF_SESSIONS));
        slab::destroy_closed();
        assert_eq!(count(), 2);

        // The ends for the server come in the order of the clients.
        let server_of_first: KRef<ServerSession> = accept();
        assert!(server_of_first.parent().is(first.parent()));
        assert!(is_signaled(server.key()));
        assert!(accept().parent().is(second.parent()));
        assert!(!is_signaled(server.key()));

        // A session counts until both ends are gone.
        drop(first);
        slab::destroy_closed();
        assert!(!is_signaled(client.key()));
        drop(server_of_first);
        slab::destroy_closed();
        assert!(is_signaled(client.key()));
        assert_eq!(count(), 1);

        // Nobody can answer sessions that the server never took.
        let third = connect().unwrap();
        drop(server);
        slab::destroy_closed();
        assert_eq!(third.send(None), Err(svc::SESSION_CLOSED));
        drop(third);
        slab::destroy_closed();
        assert_eq!(connect().err(), Some(svc::PORT_CLOSED));
        slab::destroy_closed();
        assert_eq!(count(), 1);
        assert_eq!(client.parent().name(), 5);
    });
}

#[test]
fn names_find_ports_until_the_server_is_gone() {
    const NUM_NAMES: u8 = 7;
    let kernel = Kernel::new();
    kernel.run(|| {
        let name = |index| [index; 12];
        let (server, client) = Port::create(1, false, 0).unwrap();
        for index in 1..=NUM_NAMES {
            names::add(&name(index), &client).unwrap();
        }
        assert_eq!(names::add(&name(100), &client), Err(svc::OUT_OF_RESOURCE));
        assert!(names::find(&name(2)).unwrap().is(&client));
        assert!(names::find(&name(100)).is_none());
        assert_eq!(names::remove(&name(100)), Err(svc::NOT_FOUND));
        assert_eq!(names::remove(&name(1)), Err(svc::INVALID_STATE));
        drop(client);
        drop(server);
        slab::destroy_closed();
        assert_eq!(names::remove(&name(1)), Ok(()));
        let (_server, client) = Port::create(1, false, 0).unwrap();
        assert_eq!(names::add(&name(2), &client), Err(svc::INVALID_STATE));
        for index in 2..=NUM_NAMES {
            assert_eq!(names::remove(&name(index)), Ok(()));
        }
    });
}

/// Creates a light session through a port, with the handle for the client.
fn light_session(process: &Process) -> (KRef<LightServerSession>, Handle) {
    let (server, client) = Port::create(1, true, 0).unwrap();
    let client = client.connect(process.resource_limit()).unwrap();
    let Some(KernelObject::LightServerSession(server)) = server.accept() else {
        panic!("the port has no light session");
    };
    (server, process.add_handle(client).unwrap())
}

/// Adds a function for threads that send a light request with the number of the
/// upper half of their argument.
fn light_client(log: &Log) -> ProcessAddress {
    let log = log.clone();
    add_function(move |arguments| {
        let handle = Handle(arguments[0] as u32);
        let session: KRef<LightClientSession> = current::process().get(handle).unwrap();
        let mut message = [(arguments[0] >> 32) as u32, 2, 3, 4, 5, 6, 7];
        let number = message[0];
        let result = session.send(&mut message);
        log.add(format!("{number}: {result:?} {:?}", &message[1..3]));
    })
}

fn start_client(client: ProcessAddress, session: Handle, number: u64) -> KRef<Thread> {
    let thread = new_thread(43, client, number << 32 | u64::from(session.0)).unwrap();
    Thread::run(&thread).unwrap();
    thread
}

#[test]
fn light_sessions_answer_in_order() {
    let kernel = Kernel::new();
    let log = Log::default();
    let written = log.clone();
    run_in_process(&kernel, move || {
        let process = current::process();
        let (server, session) = light_session(&process);
        let client = light_client(&log);
        for number in 1..=2 {
            start_client(client, session, number);
        }
        let mut message = [0; 7];
        server.reply_and_receive(&mut message).unwrap();
        assert_eq!(message, [1, 2, 3, 4, 5, 6, 7]);
        // One request has to be answered before the next one.
        assert_eq!(
            server.reply_and_receive(&mut message),
            Err(svc::INVALID_STATE)
        );

        // Another thread cannot answer it.
        let other = add_function({
            let log = log.clone();
            let server = process.add_handle(KernelObject::LightServerSession(server.clone()));
            let server = server.unwrap();
            move |_| {
                let process = current::process();
                let session: KRef<LightServerSession> = process.get(server).unwrap();
                process.remove_handle(server).unwrap();
                let mut message = [REPLY_FLAG; 7];
                let result = session.reply_and_receive(&mut message);
                log.add(format!("other: {result:?}"));
            }
        });
        Thread::run(&new_thread(43, other, 0).unwrap()).unwrap();

        message = [REPLY_FLAG, 20, 30, 0, 0, 0, 0];
        server.reply_and_receive(&mut message).unwrap();
        assert_eq!(message, [2, 2, 3, 4, 5, 6, 7]);

        // The client of the next reply ends before it arrives.
        let third = start_client(client, session, 3);
        message = [REPLY_FLAG, 21, 31, 0, 0, 0, 0];
        server.reply_and_receive(&mut message).unwrap();
        assert_eq!(message[0], 3);
        third.terminate().unwrap();
        let fourth = start_client(client, session, 4);
        drop((third, fourth));
        message = [REPLY_FLAG, 22, 32, 0, 0, 0, 0];
        server.reply_and_receive(&mut message).unwrap();
        assert_eq!(message[0], 4);
        process.remove_handle(session).unwrap();
        drop(server);
    });
    assert_eq!(
        written.take(),
        [
            "other: Err(Error(2001-0125, 0x0000fa01))",
            "1: Ok(()) [20, 30]",
            "2: Ok(()) [21, 31]",
            "3: Err(Error(2001-0059, 0x00007601)) [2, 3]",
            "4: Err(Error(2001-0123, 0x0000f601)) [2, 3]",
        ]
    );
}

#[test]
fn servers_of_light_sessions_can_stop_waiting() {
    let kernel = Kernel::new();
    run_in_process(&kernel, move || {
        let process = current::process();
        let (server, session) = light_session(&process);
        let main = process.add_handle(KernelObject::Thread(current::thread().clone()));
        let step = add_function(move |arguments| {
            let process = current::process();
            if arguments[0] == 0 {
                let main: KRef<Thread> = process.get(main.unwrap()).unwrap();
                sched::lock().cancel_synchronization(main.key());
            } else {
                process.remove_handle(session).unwrap();
            }
        });
        for error in [svc::CANCELLED, svc::SESSION_CLOSED] {
            let argument = u64::from(error == svc::SESSION_CLOSED);
            // The current thread is more important than this one.
            Thread::run(&new_thread(45, step, argument).unwrap()).unwrap();
            let mut message = [0; 7];
            assert_eq!(server.reply_and_receive(&mut message), Err(error));
        }
        let mut message = [REPLY_FLAG; 7];
        assert_eq!(
            server.reply_and_receive(&mut message),
            Err(svc::SESSION_CLOSED)
        );
    });
}
