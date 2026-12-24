// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Programs with sockets, the service, and a computer that a script plays.

use ams_host_socket::HostSockets;
use ams_htc::Observer;
use ams_htc::rpc::TaskTable;
use ams_htclow::{ChannelKey, DriverType, Manager, ModuleId};
use ams_htclow_mock::*;
use ams_htcs::*;
use ams_htcs_server::*;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_results::{htc, htcs, sf};
use ams_sf::{Object, Session};
use ams_svc_user::OwnedHandle;
use ams_svc_user::simulation::{run, run_shuffled};
use ams_tma::{HtcsManagerClient, IHtcsManager};
use ams_util::TimeSpan;

const OTHERS: [ChannelKey; 3] = [HTCFS, HTCMISC_CLIENT, HTCMISC_SERVER];

const RECEIVE_SMALL: u16 = 32;
const SEND_SMALL: u16 = 33;
const SHUTDOWN: u16 = 34;
const CLOSE: u16 = 35;
const CONNECT: u16 = 36;
const LISTEN: u16 = 37;
const ACCEPT: u16 = 38;
const SOCKET: u16 = 39;
const BIND: u16 = 40;
const FCNTL: u16 = 41;
const RECEIVE_LARGE: u16 = 42;
const SEND_LARGE: u16 = 43;
const SELECT: u16 = 44;

const NO_FLAGS: MessageFlags = MessageFlags::empty();
const LARGE: usize = 0x2_3456;

struct Fixture {
    manager: &'static Manager,
    host: &'static Host,
    service: &'static HtcsService,
    object: &'static HtcsManager,
    server: &'static HtcsServer,
    sockets: &'static Sockets,
    threads: Vec<JoinHandle>,
}

impl Fixture {
    fn new(manager: &'static Manager, service: &'static HtcsService) -> Self {
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        service.start();
        let server = shared(HtcsServer::new());
        let threads = (0..3)
            .map(|_| {
                let storage = shared(ThreadStorage::<0x8000>::new());
                let options = ThreadOptions::new("server", 16);
                storage.spawn(&options, || server.run()).unwrap()
            })
            .collect();
        let fixture = Self {
            manager,
            host,
            service,
            object: shared(HtcsManager::new(service)),
            server,
            sockets: shared(Sockets::new()),
            threads,
        };
        let config = Config {
            session_count: 4,
            ..Config::default()
        };
        fixture
            .sockets
            .open_with(&config, || fixture.session())
            .unwrap();
        fixture
    }

    fn session(&self) -> ams_results::Result<OwnedHandle> {
        self.server
            .connect(Object::<dyn IHtcsManager>::from_static(self.object))
    }

    fn connect(&self) -> Script {
        let computer = Computer::connect(self.manager, self.host, &OTHERS);
        settle();
        Script {
            computer,
            version: 3,
        }
    }

    fn close(self) {
        self.sockets.close();
        self.server.request_stop();
        for thread in self.threads {
            thread.join();
        }
        self.service.stop();
        self.manager.close_driver();
    }
}

macro_rules! fixture {
    () => {{
        static TASKS: TaskTable = TaskTable::new();
        static MEMORY: HtcsMemory = HtcsMemory::new();
        let manager = manager!();
        let service = HtcsService::new(manager, &TASKS, &MEMORY, shared(Observer::new()));
        Fixture::new(manager, shared(service))
    }};
}

/// The program on the computer.
struct Script {
    computer: Computer,
    /// The version of the requests after the first socket.
    version: i16,
}

impl Script {
    fn expect(&mut self, kind: u16, params: &[i64]) -> Rpc {
        let call = self.computer.next_call(HTCS);
        let mut all = [0; 5];
        all[..params.len()].copy_from_slice(params);
        assert_eq!((call.kind, call.params), (kind, all));
        self.check(&call);
        call
    }

    fn check(&self, call: &Rpc) {
        assert_eq!((call.protocol, call.category), (5, Rpc::REQUEST));
        let version = if call.kind == SOCKET { 3 } else { self.version };
        assert_eq!(call.version, version);
    }

    fn answer(&mut self, kind: u16, params: &[i64], result: &[i64], body: &[u8]) -> Rpc {
        let call = self.expect(kind, params);
        self.computer.send(HTCS, &call.answer(result, body));
        call
    }

    fn socket(&mut self, id: i64, version: i16) {
        let call = self.expect(SOCKET, &[]);
        let answer = Rpc {
            version,
            ..call.answer(&[0, id], &[])
        };
        self.computer.send(HTCS, &answer);
        self.version = version;
    }

    fn listener(&mut self, id: i64, name: &str, version: i16) {
        self.socket(id, version);
        let call = self.answer(BIND, &[id], &[0], &[]);
        assert_eq!(call.body, names(name));
        self.answer(LISTEN, &[id, 1], &[0], &[]);
    }

    fn connected(&mut self, id: i64, name: &str, version: i16) {
        self.socket(id, version);
        let call = self.answer(CONNECT, &[id], &[0], &[]);
        assert_eq!(call.body, names(name));
    }

    /// The program closes a socket, and then its object goes away.
    fn closed(&mut self, id: i64) {
        self.answer(CLOSE, &[id], &[0], &[]);
        self.answer(CLOSE, &[id], &[8], &[]);
    }

    /// Expects a request for a large transfer and returns the channel for the data.
    fn large(&mut self, kind: u16, params: [i64; 3]) -> (Rpc, ChannelKey) {
        let call = self.computer.next_call(HTCS);
        self.check(&call);
        assert_eq!((call.kind, &call.params[..3]), (kind, &params[..]));
        let first = if kind == RECEIVE_LARGE { 0x48 } else { 0x90 };
        assert_eq!(call.params[3..], [first + i64::from(call.task_id), 0]);
        let key = ChannelKey::new(ModuleId::HTCS, call.params[3] as u16);
        self.computer.forget(key);
        (call, key)
    }

    fn expect_notification(&mut self, call: &Rpc) {
        assert_eq!(self.computer.next_call(HTCS), call.notification());
    }
}

fn names(port: &str) -> Vec<u8> {
    let mut names = vec![0; 64];
    names[32..][..port.len()].copy_from_slice(port.as_bytes());
    names
}

fn address(port: &str) -> SocketAddress {
    SocketAddress::new(Name::ANY, Name::new(port))
}

fn pattern(size: usize, factor: usize) -> Vec<u8> {
    (0..size)
        .map(|index| ((index * factor) >> 3) as u8)
        .collect()
}

/// Creates a socket and connects it to `port`.
fn connected(sockets: &'static Sockets, port: &str) -> &'static Socket<'static> {
    let socket = sockets.socket().unwrap();
    socket.connect(&address(port)).unwrap();
    shared(socket)
}

#[test]
fn a_program_serves_the_computer() {
    for seed in 0..10 {
        run_shuffled(seed, || {
            let fixture = fixture!();
            let sockets = fixture.sockets;
            let program = spawn(move || {
                let listener = sockets.socket().unwrap();
                listener.bind(&address("echo")).unwrap();
                listener.listen(0).unwrap();
                // This waits for the computer.
                let (socket, peer) = listener.accept().unwrap();
                assert_eq!(peer, SocketAddress::default());
                socket.set_non_blocking(true).unwrap();
                let mut data = [0; 0x100];
                assert_eq!(
                    socket.recv(&mut data, NO_FLAGS),
                    Err(SocketError::EWOULDBLOCK)
                );
                while let size @ 1.. = socket.recv(&mut data, NO_FLAGS).unwrap() {
                    assert_eq!(socket.send(&data[..size], NO_FLAGS), Ok(size));
                }
                socket.shut_down(ShutdownType::BOTH).unwrap();
            });
            settle();
            let mut script = fixture.connect();
            script.listener(100, "echo", 4);
            script.answer(ACCEPT, &[100], &[0, 101], &[]);
            script.answer(FCNTL, &[101, 4, 4], &[0, 0], &[]);
            script.answer(RECEIVE_SMALL, &[101, 0x100, 0], &[6], &[]);
            for text in [&b"hello"[..], &[7; 0x100]] {
                script.answer(RECEIVE_SMALL, &[101, 0x100, 0], &[0], text);
                let size = text.len() as i64;
                let call = script.answer(SEND_SMALL, &[101, size, 0], &[0, size], &[]);
                assert_eq!(call.body, text);
            }
            script.answer(RECEIVE_SMALL, &[101, 0x100, 0], &[0], &[]);
            script.answer(SHUTDOWN, &[101, 2], &[0], &[]);
            script.closed(101);
            script.closed(100);
            program.join();
            fixture.close();
        });
    }
}

/// System modules only know the traits for connections.
#[test]
fn a_module_serves_the_computer() {
    run(|| {
        let fixture = fixture!();
        let sockets = fixture.sockets;
        let data = &*pattern(LARGE, 5).leak();
        let program = spawn(move || {
            let listener = HostSockets::bind(&sockets, "module").unwrap();
            assert!(HostSockets::bind(&sockets, "module").is_none());
            assert!(listener.listen());
            let connection = listener.accept().unwrap();
            let mut received = vec![0; LARGE];
            assert!(connection.receive_exact(&mut received));
            assert!(received == data);
            assert!(connection.receive_exact(&mut []));
            assert_eq!(connection.receive(&mut received[..8]), Some(3));
            assert!(connection.send_all(&data[..8]));
            // The connection ends too early.
            assert!(!connection.receive_exact(&mut received[..8]));
            assert_eq!(connection.receive(&mut received[..8]), Some(0));

            let waiting = connection.clone();
            let waiter = spawn(move || assert_eq!(waiting.receive(&mut [0; 8]), None));
            settle();
            connection.shut_down();
            waiter.join();
            assert!(!connection.send_all(&data[..8]));
            drop(connection);

            let waiting = listener.clone();
            let waiter = spawn(move || assert!(waiting.accept().is_none()));
            settle();
            listener.close();
            waiter.join();
            assert!(!listener.listen());
        });
        settle();
        let mut script = fixture.connect();
        script.listener(50, "module", 4);
        script.answer(ACCEPT, &[50], &[0, 51], &[]);
        let size = LARGE as i64;
        let (call, key) = script.large(RECEIVE_LARGE, [51, size, 2]);
        script.computer.send(HTCS, &call.answer(&[0, size], &[]));
        script.expect_notification(&call);
        script.computer.write_bulk(key, data);
        script.answer(RECEIVE_SMALL, &[51, 8, 0], &[0], b"abc");
        let call = script.answer(SEND_SMALL, &[51, 8, 0], &[0, 8], &[]);
        assert_eq!(call.body, data[..8]);
        script.answer(RECEIVE_SMALL, &[51, 8, 2], &[0], b"1234567");
        script.answer(RECEIVE_SMALL, &[51, 8, 0], &[0], &[]);

        script.expect(RECEIVE_SMALL, &[51, 8, 0]);
        script.closed(51);
        script.expect(ACCEPT, &[50]);
        script.closed(50);
        program.join();
        fixture.close();
    });
}

#[test]
fn data_of_all_sizes() {
    run(|| {
        let fixture = fixture!();
        let sockets = fixture.sockets;
        let data = &*pattern(LARGE, 5).leak();
        let small = &data[..0xDFE0];
        for version in [4, 3] {
            let mut script = fixture.connect();
            let program = spawn(move || {
                let socket = connected(sockets, "tool");
                assert_eq!(socket.send(data, NO_FLAGS), Ok(LARGE));
                assert_eq!(socket.send(small, NO_FLAGS), Ok(small.len()));

                let mut received = vec![0; LARGE];
                assert_eq!(
                    socket.recv(&mut received, MessageFlags::WAIT_ALL),
                    Ok(LARGE)
                );
                assert!(received == data);
                received.fill(0);
                // The rest needs another call.
                assert_eq!(socket.recv(&mut received, NO_FLAGS), Ok(small.len()));
                assert!(&received[..small.len()] == small && received[small.len()] == 0);
                // The connection can end before there is enough.
                received.fill(0);
                assert_eq!(socket.recv(&mut received, MessageFlags::WAIT_ALL), Ok(10));
                assert_eq!((&received[..10], received[10]), (&data[..10], 0));
                assert_eq!(socket.recv(&mut received, MessageFlags::WAIT_ALL), Ok(0));
                socket.close().unwrap();
            });
            script.connected(7, "tool", version);
            let size = LARGE as i64;
            let (call, key) = script.large(SEND_LARGE, [7, size, 0]);
            script.computer.send(HTCS, &call.notification());
            assert!(script.computer.read(key, LARGE) == data);
            script.computer.send(HTCS, &call.answer(&[0, size], &[]));
            let call = script.answer(SEND_SMALL, &[7, 0xDFE0, 0], &[0], &[]);
            assert!(call.body == small);

            let (call, key) = script.large(RECEIVE_LARGE, [7, size, 2]);
            script.computer.send(HTCS, &call.answer(&[0, size], &[]));
            script.expect_notification(&call);
            script.computer.write_bulk(key, data);
            script.answer(RECEIVE_SMALL, &[7, 0xDFE0, 0], &[0], small);
            let (call, key) = script.large(RECEIVE_LARGE, [7, size, 2]);
            script.computer.send(HTCS, &call.answer(&[0, 10], &[]));
            script.expect_notification(&call);
            script.computer.write_bulk(key, &data[..10]);
            let (call, _) = script.large(RECEIVE_LARGE, [7, size, 2]);
            script.computer.send(HTCS, &call.answer(&[0, 0], &[]));
            script.closed(7);
            program.join();
            script.computer.disconnect();
            settle();
        }
        fixture.close();
    });
}

#[test]
fn select_waits_for_sockets() {
    run(|| {
        let fixture = fixture!();
        let sockets = fixture.sockets;
        let mut script = fixture.connect();
        let program = spawn(move || {
            let first = connected(sockets, "a");
            let second = connected(sockets, "b");
            let [mut read, mut write, mut exception] = [const { SocketSet::new() }; 3];
            let empty = SocketSet::new();
            let nothing = sockets.select(&mut read, &mut write, &mut exception, None);
            assert_eq!(nothing, Err(SocketError::EINVAL));
            assert!(read.insert(first) && read.insert(second) && write.insert(second));
            let before = [&read, &write, &exception].map(SocketSet::clone);
            let select = |timeout| {
                let [mut read, mut write, mut exception] = before.clone();
                let result = sockets.select(&mut read, &mut write, &mut exception, timeout);
                (result, [read, write, exception])
            };
            let negative = Some(TimeSpan::from_millis(-1));
            assert_eq!(select(negative).0, Err(SocketError::EINVAL));

            let (result, [read, write, exception]) = select(None);
            assert_eq!(result, Ok(2));
            assert!(!read.contains(first) && read.contains(second) && read.len() == 1);
            assert!(write.contains(second) && exception == empty);
            // The time is up.
            let (result, sets) = select(Some(TimeSpan::from_millis(1500)));
            assert_eq!(result, Ok(0));
            assert_eq!(sets, before);
            assert_eq!(select(None).0, Err(SocketError::EBADF));
            for _ in 0..4 {
                assert_eq!(select(None).0, Err(SocketError::EUNKNOWN));
            }
            first.close().unwrap();
            second.close().unwrap();
        });
        script.connected(20, "a", 4);
        script.connected(21, "b", 4);
        let list = |sockets: &[i32]| -> Vec<u8> {
            sockets.iter().flat_map(|id| id.to_le_bytes()).collect()
        };
        let forever = [2, 1, 0, -1, -1];
        let call = script.answer(SELECT, &forever, &[0, 1, 1, 0], &list(&[21, 21]));
        assert_eq!(call.body, list(&[20, 21, 21]));
        script.answer(SELECT, &[2, 1, 0, 1, 500_000], &[0, 0, 0, 0], &[]);
        script.answer(SELECT, &forever, &[8, 0, 0, 0], &[]);
        // Numbers that do not fit to the list.
        script.answer(SELECT, &forever, &[0, 2, 1, 0], &list(&[21, 21]));
        script.answer(SELECT, &forever, &[0, 41, 0, 0], &list(&[21; 41]));
        script.answer(SELECT, &forever, &[0, -1, 2, 0], &list(&[21]));
        script.answer(SELECT, &forever, &[0, 0, 0, 0], &list(&[21; 121]));
        script.closed(20);
        script.closed(21);
        program.join();
        fixture.close();
    });
}

#[test]
fn closing_a_socket_ends_its_calls() {
    run(|| {
        let fixture = fixture!();
        let sockets = fixture.sockets;
        for version in [4, 3] {
            let mut script = fixture.connect();
            let listener = shared(sockets.socket().unwrap());
            listener.bind(&address("wait")).unwrap();
            listener.listen(1).unwrap();
            let waiter = spawn(|| {
                assert_eq!(listener.accept().unwrap_err(), SocketError::EINTR);
                assert_eq!(listener.accept().unwrap_err(), SocketError::EBADF);
            });
            script.listener(50, "wait", version);
            let accept = script.expect(ACCEPT, &[50]);
            let closer = spawn(|| listener.close().unwrap());
            script.closed(50);
            // This comes too late.
            script.computer.send(HTCS, &accept.answer(&[0, 51], &[]));
            closer.join();
            waiter.join();

            let program = spawn(move || {
                let socket = connected(sockets, "data");
                let waiter = spawn(|| {
                    let mut data = vec![0; LARGE];
                    let result = socket.recv(&mut data, MessageFlags::WAIT_ALL);
                    assert_eq!(result, Err(SocketError::EINTR));
                });
                settle();
                socket.close().unwrap();
                waiter.join();
            });
            script.connected(60, "data", version);
            let (call, _) = script.large(RECEIVE_LARGE, [60, LARGE as i64, 2]);
            script.answer(CLOSE, &[60], &[0], &[]);
            if version == 4 {
                script.expect_notification(&call);
            }
            // An old computer has to answer first.
            script.computer.send(HTCS, &call.answer(&[27, 0], &[]));
            script.answer(CLOSE, &[60], &[0], &[]);
            program.join();
            script.computer.disconnect();
            settle();
        }
        fixture.close();
    });
}

#[test]
fn the_computer_goes_away() {
    for seed in 0..10 {
        run_shuffled(seed, || {
            let fixture = fixture!();
            let sockets = fixture.sockets;
            let data = &*pattern(LARGE, 3).leak();
            for is_receiver in [true, false] {
                let mut script = fixture.connect();
                let program = spawn(move || {
                    let socket = connected(sockets, "tool");
                    if is_receiver {
                        let mut received = vec![0; LARGE];
                        let result = socket.recv(&mut received, MessageFlags::WAIT_ALL);
                        assert_eq!(result, Err(SocketError::ENETDOWN));
                    } else {
                        assert_eq!(socket.send(data, NO_FLAGS), Err(SocketError::EINTR));
                    }
                    assert_eq!(socket.connect(&address("tool")), Err(SocketError::ENETDOWN));
                    socket.close().unwrap();
                });
                script.connected(1, "tool", 4);
                let size = LARGE as i64;
                if is_receiver {
                    let (call, key) = script.large(RECEIVE_LARGE, [1, size, 2]);
                    script.computer.send(HTCS, &call.answer(&[0, size], &[]));
                    script.expect_notification(&call);
                    script.computer.write_bulk(key, &data[..0x1_2345]);
                } else {
                    let (call, key) = script.large(SEND_LARGE, [1, size, 0]);
                    fixture.host.set_capacity(0x1_0000);
                    script.computer.send(HTCS, &call.notification());
                    script.computer.read(key, 0x100);
                }
                settle();
                script.computer.disconnect();
                fixture.host.set_capacity(usize::MAX);
                program.join();
            }

            // A listener comes back with the next computer.
            let program = spawn(move || {
                let listener = sockets.socket().unwrap();
                listener.bind(&address("again")).unwrap();
                listener.listen(1).unwrap();
                assert_eq!(listener.accept().unwrap_err(), SocketError::EINTR);
                let (socket, _) = listener.accept().unwrap();
                let error = Err(SocketError::EINTR);
                assert_eq!(socket.recv(&mut [0; 4], NO_FLAGS), error);
            });
            let mut script = fixture.connect();
            script.listener(30, "again", 4);
            script.expect(ACCEPT, &[30]);
            script.computer.disconnect();
            settle();
            let mut script = fixture.connect();
            script.listener(40, "again", 4);
            script.answer(ACCEPT, &[40], &[0, 41], &[]);
            script.expect(RECEIVE_SMALL, &[41, 4, 0]);
            script.computer.disconnect();
            program.join();
            fixture.close();
        });
    }
}

#[test]
fn bad_answers() {
    run(|| {
        let fixture = fixture!();
        let sockets = fixture.sockets;
        let mut script = fixture.connect();
        let program = spawn(move || {
            let socket = connected(sockets, "bad");
            let mut data = vec![0; LARGE];
            let unknown = Err(SocketError::EUNKNOWN);
            assert_eq!(socket.recv(&mut data[..4], NO_FLAGS), unknown);
            for _ in 0..3 {
                assert_eq!(socket.recv(&mut data, MessageFlags::WAIT_ALL), unknown);
            }
            assert!(data.iter().all(|byte| *byte == 0));
            assert_eq!(socket.send(&data, NO_FLAGS), unknown);
            assert_eq!(socket.send(&data, NO_FLAGS), Err(SocketError(1234)));
            assert_eq!(socket.fcntl(FcntlCommand(9), 0), Err(SocketError::EINVAL));
            socket.close().unwrap();
        });
        script.connected(-5, "bad", 4);
        let size = LARGE as i64;
        script.answer(RECEIVE_SMALL, &[-5, 4, 0], &[0], b"12345");
        for bad in [-1, size + 1, i64::MIN] {
            let (call, _) = script.large(RECEIVE_LARGE, [-5, size, 2]);
            script.computer.send(HTCS, &call.answer(&[0, bad], &[]));
        }
        let (call, _) = script.large(SEND_LARGE, [-5, size, 0]);
        // It does not wait for the data.
        script
            .computer
            .send(HTCS, &call.answer(&[0, size + 1], &[]));
        let (call, _) = script.large(SEND_LARGE, [-5, size, 0]);
        script.computer.send(HTCS, &call.answer(&[1234], &[]));
        script.answer(FCNTL, &[-5, 9, 0], &[28, 3], &[]);
        script.closed(-5);
        program.join();
        fixture.close();
    });
}

#[test]
fn sockets_without_a_computer() {
    run(|| {
        let fixture = fixture!();
        let sockets = fixture.sockets;
        assert_eq!(sockets.peer_name_any(), Name::ANY);
        assert_eq!(sockets.default_host_name(), Name::DEFAULT_HOST);
        let socket = sockets.socket().unwrap();
        assert_eq!(socket.listen(1), Err(SocketError::EINVAL));
        assert_eq!(socket.accept().unwrap_err(), SocketError::EINVAL);
        socket.bind(&address("name")).unwrap();
        assert_eq!(socket.bind(&address("other")), Err(SocketError::EINVAL));
        let other = sockets.socket().unwrap();
        let in_use = other.bind(&address("name"));
        assert_eq!(in_use, Err(SocketError::EADDRINUSE));
        assert_eq!(socket.fcntl(FcntlCommand::GET_FLAGS, 0), Ok(0));
        socket.set_non_blocking(true).unwrap();
        assert_eq!(socket.fcntl(FcntlCommand::GET_FLAGS, 0), Ok(4));
        assert_eq!(socket.fcntl(FcntlCommand(5), 0), Err(SocketError::EINVAL));
        socket.listen(3).unwrap();
        assert_eq!(socket.accept().unwrap_err(), SocketError::EWOULDBLOCK);
        let not_connected = SocketError::ENOTCONN;
        assert_eq!(socket.recv(&mut [0; 4], NO_FLAGS), Err(not_connected));
        assert_eq!(socket.send(&[0; 4], NO_FLAGS), Err(not_connected));
        assert_eq!(socket.shut_down(ShutdownType::READ), Err(not_connected));
        assert_eq!(
            socket.connect(&address("pc")),
            Err(SocketError::EADDRNOTAVAIL)
        );
        let mut read = SocketSet::new();
        read.insert(&socket);
        let [write, exception] = &mut [const { SocketSet::new() }; 2];
        let result = sockets.select(&mut read, write, exception, None);
        assert_eq!(result, Err(SocketError::EINVAL));

        let mut others: Vec<_> = (2..SOCKET_COUNT_MAX)
            .map(|_| sockets.socket().unwrap())
            .collect();
        assert_eq!(sockets.socket().unwrap_err(), SocketError::EMFILE);
        others.pop();
        drop(sockets.socket().unwrap());
        drop(others);

        // Sockets do not survive the connection to the service.
        sockets.close();
        assert_eq!(sockets.socket().unwrap_err(), SocketError::ENETDOWN);
        sockets
            .open_with(&Config::default(), || fixture.session())
            .unwrap();
        let new = sockets.socket().unwrap();
        assert_eq!(new.id(), socket.id());
        assert_eq!(socket.listen(1), Err(SocketError::EBADF));
        drop(socket);
        new.bind(&address("name")).unwrap();
        fixture.close();
    });
}

#[test]
fn commands_check_their_tasks() {
    run(|| {
        let fixture = fixture!();
        let mut script = fixture.connect();
        let session = fixture.session().unwrap();
        let program = spawn(move || {
            let session = Session::new(session).unwrap();
            let manager = HtcsManagerClient::from(&session);
            assert_eq!(manager.socket(), Err(sf::NOT_SUPPORTED));
            let [(_, first), (_, second)] = [(); 2].map(|()| manager.create_socket(true).unwrap());
            let [first, second] = [first.unwrap(), second.unwrap()];
            assert_eq!(
                (first.get_primitive(), second.get_primitive()),
                (Ok(1), Ok(2))
            );

            let (id, event) = first.recv_start(4, NO_FLAGS).unwrap();
            assert!(event.is_some());
            let mut data = [0; 4];
            // Neither another socket nor another command can end it.
            let wrong = second.recv_results(&mut data, id).unwrap();
            assert_eq!(wrong, (SocketError::EINTR, -1));
            assert_eq!(first.send_results(id), Ok((SocketError::EINTR, -1)));
            assert_eq!(first.end_send(id), Ok((SocketError::EINTR, -1)));
            assert_eq!(first.accept_results(id).unwrap().0, SocketError::EINTR);
            let result = first.recv_results(&mut data, id).unwrap();
            assert_eq!((result, data), ((SocketError::NONE, 4), *b"data"));
            let again = first.recv_results(&mut data, id).unwrap();
            assert_eq!(again, (SocketError::EINTR, -1));

            assert_eq!(first.continue_send(b"1", id), Err(htc::INVALID_TASK_ID));
            let (id, _, size) = first.start_send(1, NO_FLAGS).unwrap();
            assert_eq!(size, 1);
            assert_eq!(second.continue_send(b"1", id), Err(htc::INVALID_TASK_ID));
            // The computer has answered already.
            assert_eq!(first.continue_send(b"1", id), Err(htcs::COMPLETED));
            assert_eq!(first.end_send(id), Ok((SocketError::EIO, -1)));

            let no_name = SocketAddress {
                port_name: Name([1; NAME_SIZE]),
                ..address("")
            };
            let family = SocketAddress {
                family: 1,
                ..address("")
            };
            for bad in [no_name, family] {
                assert_eq!(first.bind(bad), Ok((SocketError::EUNKNOWN, -1)));
            }
            let many = [1; SOCKET_COUNT_MAX + 1];
            let result = manager.start_select(&many, &[], &[], 0, 0);
            assert_eq!(result.unwrap_err(), htcs::INVALID_ARGUMENT);
            drop(first);
            drop(second);
        });
        script.socket(1, 4);
        script.socket(2, 4);
        let call = script.expect(RECEIVE_SMALL, &[1, 4, 0]);
        settle();
        script.computer.send(HTCS, &call.answer(&[0], b"data"));
        let (call, _) = script.large(SEND_LARGE, [1, 1, 0]);
        script.computer.send(HTCS, &call.answer(&[29], &[]));
        script.answer(CLOSE, &[1], &[0], &[]);
        script.answer(CLOSE, &[2], &[0], &[]);
        program.join();

        // Without a computer, tasks cannot start.
        script.computer.disconnect();
        settle();
        let session = Session::new(fixture.session().unwrap()).unwrap();
        let manager = HtcsManagerClient::from(&session);
        let result = manager.start_select(&[1], &[], &[], 0, 0);
        assert_eq!(result.unwrap_err(), htcs::CANCELLED);
        assert_eq!(
            manager.create_socket(true).unwrap().0,
            SocketError::ENETDOWN
        );
        drop(session);
        fixture.close();
    });
}
