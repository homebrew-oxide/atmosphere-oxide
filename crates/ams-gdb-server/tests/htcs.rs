// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A debugger on a development computer, with the real service for its sockets.

#![cfg(not(target_os = "horizon"))]

mod common;

use ams_gdb_server::Either;
use ams_gdb_server::htcs::{Htcs, PORT};
use ams_gdb_server::tcp::Tcp;
use ams_htc::Observer;
use ams_htc::rpc::TaskTable;
use ams_htclow::DriverType;
use ams_htclow_mock::{
    Computer, HTCFS, HTCMISC_CLIENT, HTCMISC_SERVER, HTCS, Host, device, manager, settle, shared,
};
use ams_htcs::{Config, Socket, Sockets};
use ams_htcs_server::{HtcsManager, HtcsMemory, HtcsServer, HtcsService};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_sf::Object;
use ams_tma::IHtcsManager;

use common::{Console, with_console};

const RECEIVE: u16 = 32;
const SEND: u16 = 33;
const CLOSE: u16 = 35;
const LISTEN: u16 = 37;
const ACCEPT: u16 = 38;
const SOCKET: u16 = 39;
const BIND: u16 = 40;

const LISTENER: i64 = 100;

type Connection = Either<Socket<'static>, ams_socket::Socket<'static>>;

/// Bytes from a debugger, and what the server says before it gets more of them.
type Exchange = (&'static [u8], &'static [u8]);

/// Answers the calls of the console for one debugger after the other.
fn serve(computer: &mut Computer, debuggers: &[&[Exchange]]) {
    let mut debuggers = debuggers.iter();
    let mut exchanges = [].iter();
    let mut connection = LISTENER;
    let mut reply: &[u8] = &[];
    let mut waiting = None;
    loop {
        let call = computer.next_call(HTCS);
        match call.kind {
            SOCKET => computer.send(HTCS, &call.answer(&[0, LISTENER], &[])),
            BIND => {
                assert_eq!(&call.body[32..][..PORT.len() + 1], b"iywys@$gdb\0");
                computer.send(HTCS, &call.answer(&[0], &[]));
            }
            LISTEN | CLOSE => computer.send(HTCS, &call.answer(&[0], &[])),
            ACCEPT => {
                assert_eq!(call.params[0], LISTENER);
                let Some(debugger) = debuggers.next() else {
                    return;
                };
                exchanges = debugger.iter();
                connection += 1;
                computer.send(HTCS, &call.answer(&[0, connection], &[]));
            }
            RECEIVE => {
                assert_eq!(call.params[0], connection);
                waiting = Some(call);
            }
            SEND => {
                assert_eq!(call.params[0], connection);
                reply = reply.strip_prefix(&call.body[..]).expect("another reply");
                computer.send(HTCS, &call.answer(&[0, call.params[1]], &[]));
            }
            kind => panic!("unexpected call {kind}"),
        }
        if reply.is_empty()
            && let Some(call) = waiting.take()
        {
            // No data is the end of the connection.
            let data;
            (data, reply) = exchanges.next().copied().unwrap_or_default();
            computer.send(HTCS, &call.answer(&[0], data));
        }
    }
}

#[test]
fn serves_debuggers_on_the_computer() {
    with_console(false, |console: Console<Connection>| {
        static TASKS: TaskTable = TaskTable::new();
        static MEMORY: HtcsMemory = HtcsMemory::new();
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        let service = HtcsService::new(manager, &TASKS, &MEMORY, shared(Observer::new()));
        let service = shared(service);
        service.start();

        let server = shared(HtcsServer::new());
        for _ in 0..3 {
            let storage = shared(ThreadStorage::<0x8000>::new());
            let options = ThreadOptions::new("htcs", 16);
            storage.spawn(&options, || server.run()).unwrap();
        }
        let object = shared(HtcsManager::new(service));
        let sockets = shared(Sockets::new());
        let connect = || server.connect(Object::<dyn IHtcsManager>::from_static(object));
        sockets.open_with(&Config::default(), connect).unwrap();

        let storage = shared(ThreadStorage::<0x8000>::new());
        let options = ThreadOptions::new("gdb", 16);
        let transport: Either<Htcs, Tcp> = Either::First(Htcs(sockets));
        let run = move || console.server.run(&transport, console.monitor);
        storage.spawn(&options, run).unwrap();
        settle();

        let mut computer =
            Computer::connect(manager, host, &[HTCFS, HTCMISC_CLIENT, HTCMISC_SERVER]);
        serve(
            &mut computer,
            &[
                &[
                    (b"+$QStartNoAck", b""),
                    (b"Mode#b0", b"+$OK#9a"),
                    (b"+$?#3f", b"$W00#b7"),
                ],
                &[(b"$vMustReplyEmpty#3a", b"+$#00")],
            ],
        );
    });
}
