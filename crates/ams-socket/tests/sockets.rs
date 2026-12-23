// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client with a small service that connects sockets with each other.

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddrV4};

use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage, sleep};
use ams_os::{ConditionVariable, Mutex};
use ams_results::{sf, socket as socket_results, svc};
use ams_sf::*;
use ams_socket::interface::*;
use ams_socket::{Protocol, *};
use ams_svc_user::simulation::{self, PROCESS_ID};
use ams_util::TimeSpan;

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn spawn(main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = shared(ThreadStorage::<0x4000>::new());
    storage
        .spawn(&ThreadOptions::new("test", 16), main)
        .unwrap()
}

fn memory(size: usize) -> &'static mut [u8] {
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    #[repr(C, align(0x1000))]
    struct Page([u8; 0x1000]);
    bytemuck::cast_slice_mut(vec![Page([0; 0x1000]); size / 0x1000].leak())
}

#[derive(Default)]
struct Entry {
    address: Address,
    is_shut_down: bool,
    /// Connections that nobody accepted yet.
    waiting: VecDeque<i32>,
    /// Data with its sender.
    received: VecDeque<(Address, Vec<u8>)>,
    peer: Option<i32>,
}

#[derive(Default)]
struct Network {
    last: i32,
    sockets: HashMap<i32, Entry>,
    log: Vec<String>,
    /// What the next command fails with.
    error: Option<Error>,
}

#[derive(Default)]
struct Service {
    network: Mutex<Network>,
    change: ConditionVariable,
}

const OK: Result<(i32, Errno)> = Ok((0, Errno::ESUCCESS));

fn fail(errno: Errno) -> Result<(i32, Errno)> {
    Ok((-1, errno))
}

impl Service {
    fn log(&self, entry: String) {
        self.network.lock().log.push(entry);
    }

    fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.network.lock().log)
    }

    fn insert(&self, entry: Entry) -> i32 {
        let mut network = self.network.lock();
        network.last += 1;
        let number = network.last;
        network.sockets.insert(number, entry);
        number
    }

    /// Waits until `take` gets something out of a socket, or until it is shut down.
    fn wait<T>(
        &self,
        socket: i32,
        flags: i32,
        take: impl Fn(&mut Entry) -> Option<T>,
    ) -> std::result::Result<Option<T>, Errno> {
        let mut network = self.network.lock();
        loop {
            let entry = network.sockets.get_mut(&socket).ok_or(Errno::EBADF)?;
            if let Some(value) = take(entry) {
                return Ok(Some(value));
            }
            if entry.is_shut_down {
                return Ok(None);
            }
            if flags & MessageFlags::DONT_WAIT.bits() != 0 {
                return Err(Errno::EAGAIN);
            }
            self.change.wait(&mut network);
        }
    }

    fn find(&self, address: InAutoSelectBuffer<'_>) -> Option<i32> {
        let address: Address = address.read(0).unwrap();
        let network = self.network.lock();
        let mut sockets = network.sockets.iter();
        let is_target = |entry: &Entry| entry.address.data[..2] == address.data[..2];
        sockets
            .find(|(_, entry)| is_target(entry) && entry.peer.is_none())
            .map(|(&number, _)| number)
    }

    fn deliver(&self, from: i32, to: i32, data: &InAutoSelectBuffer<'_>) -> Result<(i32, Errno)> {
        let mut bytes = vec![0; data.len()];
        data.copy_to(&mut bytes);
        let mut network = self.network.lock();
        let address = network.sockets[&from].address;
        let target = network.sockets.get_mut(&to).unwrap();
        target.received.push_back((address, bytes));
        self.change.notify_all();
        Ok((data.len() as i32, Errno::ESUCCESS))
    }
}

impl IClient for Service {
    fn register_client(
        &self,
        config: LibraryConfig,
        client: ClientProcessId,
        memory_size: u64,
        memory: CopyHandle,
    ) -> Result<u64> {
        assert!(memory.0.is_some());
        self.log(format!(
            "register {} {} {:#x} {} {memory_size:#x}",
            config.version, config.tcp_initial_send_size, config.tcp_max_send_size, client.0
        ));
        Ok(client.0)
    }

    fn start_monitoring(&self, client: AppletResourceUserId) -> Result {
        self.log(format!("monitor {}", client.0));
        Ok(())
    }

    fn socket(&self, family: u32, kind: u32, protocol: Protocol) -> Result<(i32, Errno)> {
        if let Some(error) = self.network.lock().error.take() {
            return Err(error);
        }
        self.log(format!("socket {family} {kind:#x} {}", protocol.0));
        match family {
            2 => Ok((self.insert(Entry::default()), Errno::ESUCCESS)),
            _ => fail(Errno::EAFNOSUPPORT),
        }
    }

    fn socket_exempt(&self, family: u32, kind: u32, protocol: Protocol) -> Result<(i32, Errno)> {
        self.log("exempt".into());
        self.socket(family, kind, protocol)
    }

    fn recv(&self, socket: i32, flags: i32, data: OutAutoSelectBuffer<'_>) -> Result<(i32, Errno)> {
        let mut address = Address::default();
        self.receive(socket, flags, data, &mut address)
    }

    fn recv_from(
        &self,
        socket: i32,
        flags: i32,
        data: OutAutoSelectBuffer<'_>,
        mut address: OutAutoSelectBuffer<'_>,
    ) -> Result<(i32, Errno, u32)> {
        let mut sender = Address::default();
        let (size, errno) = self.receive(socket, flags, data, &mut sender)?;
        address.write(0, &sender);
        Ok((size, errno, 16))
    }

    fn send(&self, socket: i32, _flags: i32, data: InAutoSelectBuffer<'_>) -> Result<(i32, Errno)> {
        let peer = self.network.lock().sockets[&socket].peer;
        match peer {
            Some(peer) => self.deliver(socket, peer, &data),
            None => fail(Errno::ENOTCONN),
        }
    }

    fn send_to(
        &self,
        socket: i32,
        _flags: i32,
        data: InAutoSelectBuffer<'_>,
        address: InAutoSelectBuffer<'_>,
    ) -> Result<(i32, Errno)> {
        match self.find(address) {
            Some(target) => self.deliver(socket, target, &data),
            None => fail(Errno::EHOSTUNREACH),
        }
    }

    fn accept(
        &self,
        socket: i32,
        mut address: OutAutoSelectBuffer<'_>,
    ) -> Result<(i32, Errno, u32)> {
        match self.wait(socket, 0, |entry| entry.waiting.pop_front()) {
            Ok(Some(client)) => {
                let network = self.network.lock();
                let peer = network.sockets[&client].peer.unwrap();
                address.write(0, &network.sockets[&peer].address);
                Ok((client, Errno::ESUCCESS, 16))
            }
            Ok(None) => Ok((-1, Errno::ECONNABORTED, 0)),
            Err(errno) => Ok((-1, errno, 0)),
        }
    }

    fn bind(&self, socket: i32, address: InAutoSelectBuffer<'_>) -> Result<(i32, Errno)> {
        let mut network = self.network.lock();
        network.sockets.get_mut(&socket).unwrap().address = address.read(0).unwrap();
        OK
    }

    fn connect(&self, socket: i32, address: InAutoSelectBuffer<'_>) -> Result<(i32, Errno)> {
        let Some(listener) = self.find(address) else {
            return fail(Errno::ECONNREFUSED);
        };
        let accepted = self.insert(Entry {
            peer: Some(socket),
            ..Entry::default()
        });
        let mut network = self.network.lock();
        network.sockets.get_mut(&socket).unwrap().peer = Some(accepted);
        let listener = network.sockets.get_mut(&listener).unwrap();
        listener.waiting.push_back(accepted);
        self.change.notify_all();
        OK
    }

    fn get_sock_name(
        &self,
        socket: i32,
        mut address: OutAutoSelectBuffer<'_>,
    ) -> Result<(i32, Errno, u32)> {
        address.write(0, &self.network.lock().sockets[&socket].address);
        Ok((0, Errno::ESUCCESS, 16))
    }

    fn listen(&self, _socket: i32, backlog: i32) -> Result<(i32, Errno)> {
        self.log(format!("listen {backlog}"));
        OK
    }

    fn set_sock_opt(
        &self,
        _socket: i32,
        level: Level,
        option: SocketOption,
        value: InAutoSelectBuffer<'_>,
    ) -> Result<(i32, Errno)> {
        let value: i32 = value.read(0).unwrap();
        self.log(format!("option {:#x} {:#x} {value}", level.0, option.0));
        OK
    }

    fn shutdown(&self, socket: i32, how: Shutdown) -> Result<(i32, Errno)> {
        self.log(format!("shutdown {}", how.0));
        let mut network = self.network.lock();
        let entry = network.sockets.get_mut(&socket).unwrap();
        entry.is_shut_down = true;
        let peer = entry.peer;
        if let Some(peer) = peer.and_then(|peer| network.sockets.get_mut(&peer)) {
            peer.is_shut_down = true;
        }
        self.change.notify_all();
        OK
    }

    fn close(&self, socket: i32) -> Result<(i32, Errno)> {
        self.log(format!("close {socket}"));
        match self.network.lock().sockets.remove(&socket) {
            Some(_) => OK,
            None => fail(Errno::EBADF),
        }
    }
}

impl Service {
    fn receive(
        &self,
        socket: i32,
        flags: i32,
        mut data: OutAutoSelectBuffer<'_>,
        sender: &mut Address,
    ) -> Result<(i32, Errno)> {
        match self.wait(socket, flags, |entry| entry.received.pop_front()) {
            Ok(Some((address, bytes))) => {
                *sender = address;
                Ok((data.copy_from(&bytes) as i32, Errno::ESUCCESS))
            }
            Ok(None) => OK,
            Err(errno) => fail(errno),
        }
    }
}

type Server = ServerManager<0, 16, 0x100>;

struct Fixture {
    server: &'static Server,
    service: &'static Service,
    sockets: &'static Sockets,
}

impl Fixture {
    fn open(&self, config: &Config) {
        let connect = || {
            let object: Object<dyn IClient> = Object::from_static(self.service);
            self.server.connect(object)
        };
        self.sockets
            .open_with(config, memory(0x4000), connect)
            .unwrap();
    }
}

fn with_service(test: impl FnOnce(&Fixture)) {
    simulation::run(|| {
        let fixture = Fixture {
            server: shared(Server::new()),
            service: shared(Service::default()),
            sockets: shared(Sockets::new()),
        };
        let server = fixture.server;
        let threads = [(); 4].map(|()| spawn(|| server.run()));
        test(&fixture);
        server.request_stop();
        threads.into_iter().for_each(JoinHandle::join);
    });
}

fn address(port: u16) -> Address {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into()
}

fn tcp(sockets: &'static Sockets) -> Socket<'static> {
    sockets
        .socket(Family::INET, SocketType::STREAM, Protocol::TCP)
        .unwrap()
}

#[test]
fn registers_the_program() {
    with_service(|fixture| {
        let handles = simulation::open_handles();
        fixture.open(&Config::SYSTEM);
        assert_eq!(
            fixture.service.take_log(),
            [
                format!("register 7 32768 0x40000 {PROCESS_ID} 0x4000"),
                format!("monitor {PROCESS_ID}"),
            ]
        );
        fixture.sockets.close();
        assert_eq!(simulation::open_handles(), handles);
    });
}

#[test]
fn needs_enough_memory() {
    let sockets = Sockets::new();
    let user = Config {
        is_system: false,
        ..Config::SYSTEM
    };
    for (config, size) in [(Config::SYSTEM, 0x3000), (user, MIN_MEMORY_SIZE - 0x1000)] {
        let result = sockets.open_with(&config, memory(size), || unreachable!());
        assert_eq!(result, Err(socket_results::INSUFFICIENT_PROVIDED_MEMORY));
    }
}

#[test]
fn exchanges_data() {
    with_service(|fixture| {
        fixture.open(&Config::SYSTEM_LIGHT);
        fixture.service.take_log();
        let sockets = fixture.sockets;
        let listener = tcp(sockets);
        let on = 1i32.to_ne_bytes();
        listener
            .set_option(Level::SOCKET, SocketOption::SO_REUSEADDR, &on)
            .unwrap();
        listener.bind(&address(80)).unwrap();
        listener.listen(3).unwrap();
        assert_eq!(listener.local_address(), Ok(address(80)));
        assert_eq!(
            fixture.service.take_log(),
            ["socket 2 0x1 6", "option 0xffff 0x4 1", "listen 3"]
        );

        let other = spawn(|| {
            let client = tcp(sockets);
            client.bind(&address(1000)).unwrap();
            client.connect(&address(80)).unwrap();
            assert_eq!(client.send(&[7; 0x300], MessageFlags::empty()), Ok(0x300));
            let mut data = [0; 8];
            assert_eq!(client.recv(&mut data, MessageFlags::empty()), Ok(2));
            assert_eq!(data[..3], [1, 2, 0]);
            // The other side ends the connection.
            assert_eq!(client.recv(&mut data, MessageFlags::empty()), Ok(0));
        });
        let (client, from) = listener.accept().unwrap();
        assert_eq!(from, address(1000));
        let mut data = [0; 0x400];
        assert_eq!(client.recv(&mut data, MessageFlags::empty()), Ok(0x300));
        assert!(data[..0x300].iter().all(|&byte| byte == 7));
        assert_eq!(client.send(&[1, 2], MessageFlags::empty()), Ok(2));
        client.shutdown(Shutdown::BOTH).unwrap();
        other.join();
        drop((client, listener));
        assert!(fixture.service.network.lock().sockets.is_empty());
        sockets.close();
    });
}

#[test]
fn exchanges_packets() {
    with_service(|fixture| {
        fixture.open(&Config::SYSTEM_LIGHT);
        let sockets = fixture.sockets;
        let [one, two] = [1, 2].map(|port| {
            let socket = sockets
                .socket_exempt(
                    Family::INET,
                    SocketType::DATAGRAM.non_blocking(),
                    Protocol::UDP,
                )
                .unwrap();
            socket.bind(&address(port)).unwrap();
            socket
        });
        assert_eq!(
            fixture.service.take_log()[2..4],
            ["exempt", "socket 2 0x20000002 17"]
        );
        let none = MessageFlags::empty();
        assert_eq!(one.send_to(b"packet", none, &address(2)), Ok(6));
        assert_eq!(
            one.send_to(b"packet", none, &address(3)),
            Err(Errno::EHOSTUNREACH)
        );
        let mut data = [0; 8];
        assert_eq!(two.recv_from(&mut data, none), Ok((6, address(1))));
        assert_eq!(data, *b"packet\0\0");
        let result = two.recv_from(&mut data, MessageFlags::DONT_WAIT);
        assert_eq!(result, Err(Errno::EAGAIN));

        // The service does not see these.
        assert_eq!(two.recv(&mut [], none), Ok(0));
        assert_eq!(two.recv_from(&mut [], none), Ok((0, Address::default())));
        assert_eq!(two.send(&[], none), Ok(0));
        assert_eq!(two.send_to(&[], none, &address(3)), Ok(0));
    });
}

#[test]
fn shutdown_wakes_up_a_waiting_thread() {
    with_service(|fixture| {
        fixture.open(&Config::SYSTEM_LIGHT);
        let listener = shared(tcp(fixture.sockets));
        let other = spawn(|| assert_eq!(listener.accept().unwrap_err(), Errno::ECONNABORTED));
        sleep(TimeSpan::from_millis(1));
        listener.shutdown(Shutdown::BOTH).unwrap();
        other.join();
    });
}

#[test]
fn waits_for_a_free_session() {
    with_service(|fixture| {
        fixture.open(&Config {
            concurrency: 1,
            ..Config::SYSTEM_LIGHT
        });
        let sockets = fixture.sockets;
        let service = fixture.service;
        let socket = shared(tcp(sockets));
        let waiting = spawn(|| {
            let mut data = [0; 4];
            assert_eq!(socket.recv(&mut data, MessageFlags::empty()), Ok(1));
        });
        sleep(TimeSpan::from_millis(1));
        let other = spawn(|| drop(tcp(sockets)));
        sleep(TimeSpan::from_millis(1));
        service.take_log();
        sleep(TimeSpan::from_millis(1));
        assert!(service.take_log().is_empty());

        let mut network = service.network.lock();
        let entry = network.sockets.get_mut(&socket.number()).unwrap();
        entry.received.push_back((Address::default(), vec![1]));
        service.change.notify_all();
        drop(network);
        waiting.join();
        other.join();
        assert_eq!(service.take_log(), ["socket 2 0x1 6", "close 2"]);
    });
}

#[test]
fn reports_errors() {
    with_service(|fixture| {
        let sockets = fixture.sockets;
        let socket = || sockets.socket(Family::INET, SocketType::STREAM, Protocol::TCP);
        assert_eq!(socket().unwrap_err(), Errno::EINVAL);
        fixture.open(&Config::SYSTEM);
        let result = sockets.socket(Family::INET6, SocketType::STREAM, Protocol::TCP);
        assert_eq!(result.unwrap_err(), Errno::EAFNOSUPPORT);

        for (error, errno) in [
            (svc::INVALID_CURRENT_MEMORY, Errno::EFAULT),
            (svc::OUT_OF_ADDRESS_SPACE, Errno::EFAULT),
            (sf::hipc::OUT_OF_SESSION_MEMORY, Errno::EAGAIN),
        ] {
            fixture.service.network.lock().error = Some(error);
            assert_eq!(socket().unwrap_err(), errno);
        }

        // A socket of an old connection does not touch the new one.
        let old = socket().unwrap();
        sockets.close();
        assert_eq!(old.listen(1), Err(Errno::EINVAL));
        fixture.open(&Config::SYSTEM);
        fixture.service.take_log();
        assert_eq!(old.listen(1), Err(Errno::EINVAL));
        drop(old);
        assert!(fixture.service.take_log().is_empty());
    });
}
