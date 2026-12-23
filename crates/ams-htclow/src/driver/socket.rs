// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::net::{Ipv4Addr, SocketAddrV4};

use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, Event, MEMORY_PAGE_SIZE, Mutex, RwLock, expect_success};
use ams_results::Result;
use ams_results::htclow::{
    CANCELLED, SOCKET_ACCEPT_ERROR, SOCKET_BIND_ERROR, SOCKET_GET_SOCK_NAME_ERROR,
    SOCKET_LISTEN_ERROR, SOCKET_RECEIVE_ERROR, SOCKET_RECEIVE_FROM_ERROR, SOCKET_SEND_ERROR,
    SOCKET_SEND_TO_ERROR, SOCKET_SET_SOCK_OPT_ERROR, SOCKET_SOCKET_EXEMPT_ERROR,
};
use ams_socket::{
    Config, Family, Level, MessageFlags, Protocol, Shutdown, Socket, SocketOption, SocketType,
    Sockets,
};
use ams_util::TimeSpan;

use super::Driver;
use super::discovery::{self, Header, auto_connect_request, beacon_response};
use crate::control::DeviceInfo;
use crate::types::DriverType;

/// The port that computers connect to.
const PORT: u16 = 20180;

const RETRY_DELAY: TimeSpan = TimeSpan::from_secs(5);

const STACK_SIZE: usize = 0x4000;

/// The configuration for the sockets of a [`SocketDriver`].
///
/// Three calls can wait for the network at a time, and one more has to get through to end them.
#[doc(alias = "SocketConfig")]
pub const SOCKET_CONFIG: Config = Config {
    concurrency: 4,
    ..Config::SYSTEM
};

/// The size of the memory to open the sockets with.
#[doc(alias = "SocketRequiredSize")]
pub const SOCKET_MEMORY_SIZE: usize = (SOCKET_CONFIG.tcp_socket_memory_size()
    + SOCKET_CONFIG.udp_socket_memory_size())
.next_multiple_of(MEMORY_PAGE_SIZE);

/// The addresses of a connection.
#[derive(Clone, Copy, Debug)]
struct Addresses {
    console: SocketAddrV4,
    computer: SocketAddrV4,
}

#[derive(Debug)]
struct Reconnect {
    device: DeviceInfo,
    /// The connection that is there, or that has just ended.
    last: Option<Addresses>,
    /// The connection to ask for again after sleep.
    #[doc(alias = "m_auto_connect_reserved")]
    reserved: Option<Addresses>,
}

/// Waits for computers in the network, and answers those that look for consoles.
///
/// The sockets must be open with [`SOCKET_CONFIG`] and [`SOCKET_MEMORY_SIZE`] bytes while the
/// driver is. It keeps them during sleep.
pub struct SocketDriver {
    sockets: &'static Sockets,
    /// Waits for computers.
    server: RwLock<Option<Socket<'static>>>,
    client: RwLock<Option<Socket<'static>>>,
    reconnect: Mutex<Reconnect>,
    discovery: RwLock<Option<Socket<'static>>>,
    discovery_storage: ThreadStorage<STACK_SIZE>,
    discovery_thread: Mutex<Option<JoinHandle>>,
    end_discovery: Event,
}

fn any_address(port: u16) -> ams_socket::Address {
    SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into()
}

/// Wakes up the threads that wait for a socket. They do not close it before that.
fn shut_down(socket: &RwLock<Option<Socket<'_>>>) {
    if let Some(socket) = &*socket.read() {
        // This fails if the other side was faster.
        let _ = socket.shutdown(Shutdown::BOTH);
    }
}

impl SocketDriver {
    pub const fn new(sockets: &'static Sockets) -> Self {
        Self {
            sockets,
            server: RwLock::new(None),
            client: RwLock::new(None),
            reconnect: Mutex::new(Reconnect {
                device: DeviceInfo::empty(),
                last: None,
                reserved: None,
            }),
            discovery: RwLock::new(None),
            discovery_storage: ThreadStorage::new(),
            discovery_thread: Mutex::new(None),
            end_discovery: Event::new(false, ClearMode::Manual),
        }
    }

    fn create_socket(&self, kind: SocketType, protocol: Protocol) -> Result<Socket<'static>> {
        self.sockets
            .socket_exempt(Family::INET, kind, protocol)
            .map_err(|_| SOCKET_SOCKET_EXEMPT_ERROR)
    }

    fn create_server_socket(&self) -> Result<Socket<'static>> {
        let socket = self.create_socket(SocketType::STREAM, Protocol::TCP)?;
        socket
            .set_option(
                Level::SOCKET,
                SocketOption::SO_REUSEADDR,
                &1u32.to_ne_bytes(),
            )
            .map_err(|_| SOCKET_SET_SOCK_OPT_ERROR)?;
        socket
            .bind(&any_address(PORT))
            .map_err(|_| SOCKET_BIND_ERROR)?;
        socket.listen(1).map_err(|_| SOCKET_LISTEN_ERROR)?;
        Ok(socket)
    }

    #[doc(alias = "ConnectThread")]
    fn accept(&self) -> Result<Socket<'static>> {
        let server = self.server.read();
        let server = server.as_ref().ok_or(CANCELLED)?;
        let (client, address) = server.accept().map_err(|_| SOCKET_ACCEPT_ERROR)?;
        client
            .set_option(Level::TCP, SocketOption::TCP_NODELAY, &1u32.to_ne_bytes())
            .map_err(|_| SOCKET_SET_SOCK_OPT_ERROR)?;
        let local = client
            .local_address()
            .map_err(|_| SOCKET_GET_SOCK_NAME_ERROR)?;
        self.reconnect.lock().last = local
            .to_v4()
            .zip(address.to_v4())
            .map(|(console, computer)| Addresses { console, computer });
        Ok(client)
    }

    /// Asks the computer from before the sleep to connect again.
    #[doc(alias = "DoAutoConnect")]
    fn request_connection(&self) {
        let (device, reserved) = {
            let mut reconnect = self.reconnect.lock();
            reconnect.last = None;
            (reconnect.device, reconnect.reserved.take())
        };
        let Some(Addresses { console, computer }) = reserved else {
            return;
        };
        if let Ok(socket) = self.create_socket(SocketType::DATAGRAM, Protocol::UDP) {
            let datagram = auto_connect_request(&device, console);
            let address = SocketAddrV4::new(*computer.ip(), discovery::PORT);
            // The computer can also connect on its own.
            let _ = socket.send_to(&datagram, MessageFlags::empty(), &address.into());
        }
    }

    #[doc(alias = "SocketDiscoveryManager")]
    #[doc(alias = "ThreadFunc")]
    fn run_discovery(&self) {
        while !self.end_discovery.try_wait() {
            // The network can be away for a while.
            let _ = self.answer_queries();
            *self.discovery.write() = None;
            self.end_discovery.wait_timeout(RETRY_DELAY);
        }
    }

    #[doc(alias = "DoDiscovery")]
    fn answer_queries(&self) -> Result {
        let socket = self.create_socket(SocketType::DATAGRAM, Protocol::UDP)?;
        socket
            .bind(&any_address(discovery::PORT))
            .map_err(|_| SOCKET_BIND_ERROR)?;
        *self.discovery.write() = Some(socket);
        let device = self.reconnect.lock().device;

        let socket = self.discovery.read();
        let socket = socket.as_ref().ok_or(CANCELLED)?;
        while !self.end_discovery.try_wait() {
            let mut header = [0; Header::SIZE];
            let (size, mut sender) = socket
                .recv_from(&mut header, MessageFlags::empty())
                .map_err(|_| SOCKET_RECEIVE_FROM_ERROR)?;
            if size != header.len() {
                continue;
            }
            let Some(body_size) = Header::read_query(&header) else {
                continue;
            };
            if body_size > 0 {
                // The body is a datagram of its own. What it says does not matter.
                let mut body = [0; discovery::MAX_QUERY_SIZE];
                let (size, body_sender) = socket
                    .recv_from(&mut body[..body_size], MessageFlags::empty())
                    .map_err(|_| SOCKET_RECEIVE_FROM_ERROR)?;
                if size != body_size {
                    continue;
                }
                sender = body_sender;
            }
            socket
                .send_to(&beacon_response(&device), MessageFlags::empty(), &sender)
                .map_err(|_| SOCKET_SEND_TO_ERROR)?;
        }
        Ok(())
    }
}

impl Driver for SocketDriver {
    fn driver_type(&self) -> DriverType {
        DriverType::Socket
    }

    #[doc(alias = "OnDriverOpen")]
    fn open(&'static self, device: &DeviceInfo) -> Result {
        self.reconnect.lock().device = *device;
        self.end_discovery.clear();
        let options = ThreadOptions::new("HtclowDiscovery", 10);
        let thread = self
            .discovery_storage
            .spawn(&options, || self.run_discovery());
        *self.discovery_thread.lock() = Some(expect_success(thread));
        Ok(())
    }

    #[doc(alias = "OnDriverClose")]
    fn close(&self) {
        self.end_discovery.signal();
        shut_down(&self.discovery);
        if let Some(thread) = self.discovery_thread.lock().take() {
            thread.join();
        }
    }

    fn connect(&self, cancel: &Event) -> Result {
        *self.server.write() = Some(self.create_server_socket()?);
        // `cancel` is signaled before the call that shuts down the socket.
        let result = if cancel.try_wait() {
            Err(CANCELLED)
        } else {
            self.request_connection();
            self.accept()
        };
        *self.server.write() = None;
        *self.client.write() = Some(result?);
        if cancel.try_wait() {
            self.shut_down();
            return Err(CANCELLED);
        }
        Ok(())
    }

    fn shut_down(&self) {
        shut_down(&self.client);
        *self.client.write() = None;
    }

    fn send(&self, data: &[u8]) -> Result {
        let client = self.client.read();
        let client = client.as_ref().ok_or(SOCKET_SEND_ERROR)?;
        let mut sent = 0;
        while sent < data.len() {
            match client.send(&data[sent..], MessageFlags::empty()) {
                Ok(size) if size > 0 => sent += size,
                _ => return Err(SOCKET_SEND_ERROR),
            }
        }
        Ok(())
    }

    fn receive(&self, data: &mut [u8]) -> Result {
        let client = self.client.read();
        let client = client.as_ref().ok_or(SOCKET_RECEIVE_ERROR)?;
        let mut received = 0;
        while received < data.len() {
            match client.recv(&mut data[received..], MessageFlags::empty()) {
                Ok(size) if size > 0 => received += size,
                _ => return Err(SOCKET_RECEIVE_ERROR),
            }
        }
        Ok(())
    }

    fn cancel(&self) {
        shut_down(&self.server);
        shut_down(&self.client);
    }

    #[doc(alias = "ReserveAutoConnect")]
    fn suspend(&self) {
        let mut reconnect = self.reconnect.lock();
        reconnect.reserved = reconnect.last.take();
    }

    fn resume(&'static self, _device: &DeviceInfo) {}
}

impl fmt::Debug for SocketDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SocketDriver").finish_non_exhaustive()
    }
}
