// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client with its sessions, and sockets.

use core::fmt;

use ams_os::{ConditionVariable, Mutex, RwLock, TransferMemory, abort_with};
use ams_results::{Result as SfResult, sf, svc};
use ams_sf::{AppletResourceUserId, SendProcessId, Session};
use ams_sm::{ServiceManager, ServiceName};
use ams_svc::MemoryPermission;
use ams_svc_user::OwnedHandle;

use crate::interface::{BsdClient, LibraryConfig};
use crate::{
    Address, Config, Errno, Family, Level, MAX_CONCURRENCY, MessageFlags, Protocol, Shutdown,
    SocketOption, SocketType,
};

/// The connection to the service. The sessions close before the memory comes back.
#[derive(Debug)]
struct Connection {
    sessions: [Option<Session>; MAX_CONCURRENCY],
    /// A bit for each session that no call uses.
    free: Mutex<u16>,
    released: ConditionVariable,
    _monitor: Session,
    _memory: TransferMemory,
}

impl Connection {
    fn open(
        client: OwnedHandle,
        monitor: OwnedHandle,
        config: &Config,
        memory: TransferMemory,
    ) -> SfResult<Self> {
        let client = Session::new(client)?;
        let monitor = Session::new(monitor)?;
        let id = BsdClient::from(&client).register_client(
            LibraryConfig {
                version: config.version,
                tcp_initial_send_size: config.tcp_initial_send_size,
                tcp_initial_receive_size: config.tcp_initial_receive_size,
                tcp_max_send_size: config.tcp_max_send_size,
                tcp_max_receive_size: config.tcp_max_receive_size,
                udp_send_size: config.udp_send_size,
                udp_receive_size: config.udp_receive_size,
                efficiency: config.efficiency,
            },
            SendProcessId,
            memory.size() as u64,
            memory.handle(),
        )?;
        BsdClient::from(&monitor).start_monitoring(AppletResourceUserId(id))?;

        let mut sessions = [const { None }; MAX_CONCURRENCY];
        let (first, others) = sessions[..config.concurrency].split_at_mut(1);
        for session in others {
            *session = Some(client.try_clone()?);
        }
        first[0] = Some(client);
        Ok(Self {
            sessions,
            free: Mutex::new((1 << config.concurrency) - 1),
            released: ConditionVariable::new(),
            _monitor: monitor,
            _memory: memory,
        })
    }

    /// Runs a command on a free session, and waits until there is one.
    fn call<T>(&self, command: impl FnOnce(BsdClient<&Session>) -> SfResult<T>) -> SfResult<T> {
        let mut free = self.free.lock();
        self.released.wait_while(&mut free, |free| *free == 0);
        let index = free.trailing_zeros();
        *free &= !(1 << index);
        drop(free);

        let result = match &self.sessions[index as usize] {
            Some(session) => command(session.into()),
            None => unreachable!("only sessions that exist are free"),
        };
        *self.free.lock() |= 1 << index;
        self.released.notify_one();
        result
    }
}

/// Turns an error of the communication with the service into one of the socket.
#[doc(alias = "TranslateResultToBsdError")]
fn translate(error: ams_results::Error) -> Errno {
    if error == svc::INVALID_CURRENT_MEMORY || error == svc::OUT_OF_ADDRESS_SPACE {
        Errno::EFAULT
    } else if sf::hipc::COMMUNICATION_ERROR.contains(error) {
        Errno::EL3HLT
    } else if sf::hipc::OUT_OF_RESOURCE.contains(error) {
        Errno::EAGAIN
    } else {
        abort_with(error)
    }
}

/// The size of a transfer, which the service cannot count above 32 bits.
fn check_size(size: usize) -> Result<(), Errno> {
    u32::try_from(size).map(drop).map_err(|_| Errno::EFAULT)
}

impl State {
    /// Runs a command and returns its number.
    fn number(
        &self,
        command: impl FnOnce(BsdClient<&Session>) -> SfResult<(i32, Errno)>,
    ) -> Result<u32, Errno> {
        let connection = self.connection.as_ref().ok_or(Errno::EINVAL)?;
        let (number, errno) = connection.call(command).map_err(translate)?;
        u32::try_from(number).map_err(|_| errno)
    }
}

/// The client of the service, which usually is a `static`.
///
/// Its functions and the ones of its sockets fail with [`Errno::EINVAL`] after the connection closed.
#[derive(Debug)]
pub struct Sockets {
    state: RwLock<State>,
}

#[derive(Debug)]
struct State {
    connection: Option<Connection>,
    /// How often the connection was closed, because the numbers of old sockets come back.
    generation: u32,
}

impl Sockets {
    pub const fn new() -> Self {
        Self {
            state: RwLock::new(State {
                connection: None,
                generation: 0,
            }),
        }
    }

    /// Connects to the service and lends it memory for the data of all sockets.
    ///
    /// The memory does not come back, because the service can use it even after the end of the
    /// connection.
    ///
    /// # Errors
    ///
    /// [`INSUFFICIENT_PROVIDED_MEMORY`](ams_results::socket::INSUFFICIENT_PROVIDED_MEMORY) if the
    /// memory is smaller than [`MIN_SYSTEM_MEMORY_SIZE`](crate::MIN_SYSTEM_MEMORY_SIZE), or
    /// [`MIN_MEMORY_SIZE`](crate::MIN_MEMORY_SIZE) for a program that is not part of the system.
    ///
    /// # Panics
    ///
    /// Panics if the client is open, if the memory is not made of whole pages, or if a number in
    /// the configuration is out of range.
    #[doc(alias = "Initialize")]
    pub fn open(
        &self,
        services: &ServiceManager,
        config: &Config,
        memory: &'static mut [u8],
    ) -> SfResult {
        self.open_with(config, memory, || {
            services.get_service(ServiceName::new(match config.is_system {
                true => "bsd:s",
                false => "bsd:u",
            }))
        })
    }

    /// Like [`Self::open`], with a function that opens a session with the service.
    pub fn open_with(
        &self,
        config: &Config,
        memory: &'static mut [u8],
        mut connect: impl FnMut() -> SfResult<OwnedHandle>,
    ) -> SfResult {
        let mut state = self.state.write();
        assert!(state.connection.is_none(), "the sockets are open already");
        config.check(memory)?;
        let memory = TransferMemory::create(memory, MemoryPermission::NONE)?;
        state.connection = Some(Connection::open(connect()?, connect()?, config, memory)?);
        Ok(())
    }

    /// Ends the connection, which closes all sockets in the service.
    ///
    /// This waits for calls that are running. Shut down sockets that wait for the network first.
    #[doc(alias = "Finalize")]
    pub fn close(&self) {
        let mut state = self.state.write();
        state.connection = None;
        state.generation = state.generation.wrapping_add(1);
    }

    /// Creates a socket and returns it.
    fn create(
        &self,
        command: impl FnOnce(BsdClient<&Session>) -> SfResult<(i32, Errno)>,
    ) -> Result<Socket<'_>, Errno> {
        let state = self.state.read();
        Ok(Socket {
            sockets: self,
            generation: state.generation,
            number: state.number(command)? as i32,
        })
    }

    #[doc(alias = "Socket")]
    pub fn socket(
        &self,
        family: Family,
        kind: SocketType,
        protocol: Protocol,
    ) -> Result<Socket<'_>, Errno> {
        self.create(|client| client.socket(family.0.into(), kind.0, protocol))
    }

    /// Creates a socket that the service leaves alone when it shuts down all others.
    #[doc(alias = "SocketExempt")]
    pub fn socket_exempt(
        &self,
        family: Family,
        kind: SocketType,
        protocol: Protocol,
    ) -> Result<Socket<'_>, Errno> {
        self.create(|client| client.socket_exempt(family.0.into(), kind.0, protocol))
    }
}

impl Default for Sockets {
    fn default() -> Self {
        Self::new()
    }
}

/// A socket, which closes when it is dropped.
///
/// Threads can share it. For example, one can use [`Self::shutdown`] to wake up others that wait in
/// [`Self::accept`] or [`Self::recv`].
pub struct Socket<'a> {
    sockets: &'a Sockets,
    generation: u32,
    number: i32,
}

impl<'a> Socket<'a> {
    /// Runs a command and returns its number.
    fn call(
        &self,
        command: impl FnOnce(BsdClient<&Session>) -> SfResult<(i32, Errno)>,
    ) -> Result<u32, Errno> {
        let state = self.sockets.state.read();
        if state.generation != self.generation {
            return Err(Errno::EINVAL);
        }
        state.number(command)
    }

    /// Runs a command that writes an address, and returns its number and the address.
    fn call_with_address(
        &self,
        command: impl FnOnce(BsdClient<&Session>, &mut [u8]) -> SfResult<(i32, Errno, u32)>,
    ) -> Result<(u32, Address), Errno> {
        let mut address = Address::default();
        let bytes = bytemuck::bytes_of_mut(&mut address);
        let number = self.call(|client| {
            let (number, errno, _) = command(client, bytes)?;
            Ok((number, errno))
        })?;
        Ok((number, address))
    }

    /// Returns the number of the socket in the service.
    pub fn number(&self) -> i32 {
        self.number
    }

    /// Receives data and returns its size, which is zero after the end of the connection.
    #[doc(alias = "Recv")]
    pub fn recv(&self, data: &mut [u8], flags: MessageFlags) -> Result<usize, Errno> {
        if data.is_empty() {
            return Ok(0);
        }
        check_size(data.len())?;
        self.call(|client| client.recv(self.number, flags.bits(), data))
            .map(|size| size as usize)
    }

    /// Like [`Self::recv`], and returns who sent the data.
    #[doc(alias = "RecvFrom")]
    pub fn recv_from(
        &self,
        data: &mut [u8],
        flags: MessageFlags,
    ) -> Result<(usize, Address), Errno> {
        if data.is_empty() {
            return Ok((0, Address::default()));
        }
        check_size(data.len())?;
        self.call_with_address(|client, address| {
            client.recv_from(self.number, flags.bits(), data, address)
        })
        .map(|(size, address)| (size as usize, address))
    }

    /// Sends data and returns how much of it the service took.
    #[doc(alias = "Send")]
    pub fn send(&self, data: &[u8], flags: MessageFlags) -> Result<usize, Errno> {
        if data.is_empty() {
            return Ok(0);
        }
        check_size(data.len())?;
        self.call(|client| client.send(self.number, flags.bits(), data))
            .map(|size| size as usize)
    }

    #[doc(alias = "SendTo")]
    pub fn send_to(
        &self,
        data: &[u8],
        flags: MessageFlags,
        address: &Address,
    ) -> Result<usize, Errno> {
        if data.is_empty() {
            return Ok(0);
        }
        check_size(data.len())?;
        let address = bytemuck::bytes_of(address);
        self.call(|client| client.send_to(self.number, flags.bits(), data, address))
            .map(|size| size as usize)
    }

    #[doc(alias = "Shutdown")]
    pub fn shutdown(&self, how: Shutdown) -> Result<(), Errno> {
        self.call(|client| client.shutdown(self.number, how))
            .map(drop)
    }

    /// Waits for a connection. Returns a socket for it and the address of the other side.
    #[doc(alias = "Accept")]
    pub fn accept(&self) -> Result<(Socket<'a>, Address), Errno> {
        self.call_with_address(|client, address| client.accept(self.number, address))
            .map(|(number, address)| {
                let socket = Socket {
                    number: number as i32,
                    ..*self
                };
                (socket, address)
            })
    }

    #[doc(alias = "Bind")]
    pub fn bind(&self, address: &Address) -> Result<(), Errno> {
        let address = bytemuck::bytes_of(address);
        self.call(|client| client.bind(self.number, address))
            .map(drop)
    }

    #[doc(alias = "Connect")]
    pub fn connect(&self, address: &Address) -> Result<(), Errno> {
        let address = bytemuck::bytes_of(address);
        self.call(|client| client.connect(self.number, address))
            .map(drop)
    }

    /// Returns the address of this side.
    #[doc(alias = "GetSockName")]
    pub fn local_address(&self) -> Result<Address, Errno> {
        self.call_with_address(|client, address| client.get_sock_name(self.number, address))
            .map(|(_, address)| address)
    }

    /// Sets an option. Most of them have a value of the type `i32`.
    #[doc(alias = "SetSockOpt")]
    pub fn set_option(
        &self,
        level: Level,
        option: SocketOption,
        value: &[u8],
    ) -> Result<(), Errno> {
        self.call(|client| client.set_sock_opt(self.number, level, option, value))
            .map(drop)
    }

    #[doc(alias = "Listen")]
    pub fn listen(&self, backlog: i32) -> Result<(), Errno> {
        self.call(|client| client.listen(self.number, backlog))
            .map(drop)
    }
}

impl Drop for Socket<'_> {
    #[doc(alias = "Close")]
    fn drop(&mut self) {
        // There is nothing left to do with the socket after an error.
        let _ = self.call(|client| client.close(self.number));
    }
}

impl fmt::Debug for Socket<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Socket").field(&self.number).finish()
    }
}
