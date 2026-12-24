// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::RwLock;
use ams_results::Result as SfResult;
use ams_sm::{ServiceManager, ServiceName};
use ams_svc_user::OwnedHandle;
use ams_tma::{
    FcntlCommand, MessageFlags, Name, SESSION_COUNT_MAX, ShutdownType, SocketAddress, SocketError,
    StatusFlags,
};
use ams_util::TimeSpan;

use crate::remote::Service;
use crate::set::SocketSet;
use crate::table::Table;

/// How to open [`Sockets`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// How many calls can wait for the service at the same time.
    pub session_count: usize,
    /// Sockets disconnect while the program is in the background.
    #[doc(alias = "InitializeForDisableDisconnectionEmulation")]
    pub emulates_disconnection: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            session_count: SESSION_COUNT_MAX,
            emulates_disconnection: true,
        }
    }
}

#[derive(Debug)]
struct State {
    table: Option<Table>,
    /// How often the connection was closed, because the IDs of old sockets come back.
    generation: u32,
}

/// The connection to the service, which usually is a `static`.
///
/// Its functions and the ones of its sockets fail with [`SocketError::ENETDOWN`] while it is closed.
#[derive(Debug)]
pub struct Sockets {
    state: RwLock<State>,
}

impl Sockets {
    pub const fn new() -> Self {
        Self {
            state: RwLock::new(State {
                table: None,
                generation: 0,
            }),
        }
    }

    /// Connects to the service.
    ///
    /// # Panics
    ///
    /// Panics if the sockets are open, or the number of sessions is not between 1 and 16.
    #[doc(alias = "Initialize")]
    #[doc(alias = "InitializeForSystem")]
    pub fn open(&self, services: &ServiceManager, config: &Config) -> SfResult {
        self.open_with(config, || services.get_service(ServiceName::new("htcs")))
    }

    /// Like [`Self::open`], with a function that opens a session with the service.
    pub fn open_with(
        &self,
        config: &Config,
        mut connect: impl FnMut() -> SfResult<OwnedHandle>,
    ) -> SfResult {
        let mut state = self.state.write();
        assert!(state.table.is_none(), "the sockets are open already");
        assert!(
            (1..=SESSION_COUNT_MAX).contains(&config.session_count),
            "the number of sessions is wrong"
        );
        state.table = Some(Table::new(Service::new(
            connect()?,
            connect()?,
            config.session_count,
            config.emulates_disconnection,
        )?));
        Ok(())
    }

    #[doc(alias = "IsInitialized")]
    pub fn is_open(&self) -> bool {
        self.state.read().table.is_some()
    }

    /// Ends the connection, which closes all sockets.
    ///
    /// This waits for calls that are running. Close sockets that wait for something first.
    #[doc(alias = "Finalize")]
    pub fn close(&self) {
        let mut state = self.state.write();
        state.table = None;
        state.generation = state.generation.wrapping_add(1);
    }

    fn call<T>(
        &self,
        generation: Option<u32>,
        f: impl FnOnce(&Table) -> Result<T, SocketError>,
    ) -> Result<T, SocketError> {
        let state = self.state.read();
        if generation.is_some_and(|generation| generation != state.generation) {
            return Err(SocketError::EBADF);
        }
        f(state.table.as_ref().ok_or(SocketError::ENETDOWN)?)
    }

    /// Creates a socket. There are up to [`SOCKET_COUNT_MAX`](crate::SOCKET_COUNT_MAX).
    #[doc(alias = "Socket")]
    pub fn socket(&self) -> Result<Socket<'_>, SocketError> {
        let state = self.state.read();
        let table = state.table.as_ref().ok_or(SocketError::ENETDOWN)?;
        Ok(Socket {
            sockets: self,
            generation: state.generation,
            id: table.create(None)?,
        })
    }

    #[doc(alias = "GetPeerNameAny")]
    pub fn peer_name_any(&self) -> Name {
        self.call(None, |table| Ok(table.service.peer_name_any()))
            .unwrap_or(Name::ANY)
    }

    #[doc(alias = "GetDefaultHostName")]
    pub fn default_host_name(&self) -> Name {
        self.call(None, |table| Ok(table.service.default_host_name()))
            .unwrap_or(Name::DEFAULT_HOST)
    }

    /// Waits until a socket can be read, can be written or has an exception.
    ///
    /// Leaves the sockets for which this is so in the sets and returns their number. If it is zero,
    /// because the time is up, the sets are as before. Without a timeout, this waits forever.
    ///
    /// # Errors
    ///
    /// [`SocketError::EINVAL`] if there are no sockets, if none of them is on a computer, or if the
    /// timeout is negative.
    #[doc(alias = "Select")]
    pub fn select(
        &self,
        read: &mut SocketSet,
        write: &mut SocketSet,
        exception: &mut SocketSet,
        timeout: Option<TimeSpan>,
    ) -> Result<usize, SocketError> {
        if timeout.is_some_and(|timeout| timeout < TimeSpan::ZERO) {
            return Err(SocketError::EINVAL);
        }
        self.call(None, |table| {
            table.select([read, write, exception], timeout)
        })
    }
}

impl Default for Sockets {
    fn default() -> Self {
        Self::new()
    }
}

/// A socket, which closes when it is dropped.
///
/// Threads can share it. For example, one can use [`Self::close`] to wake up others that wait in
/// [`Self::accept`] or [`Self::recv`].
#[derive(Debug)]
pub struct Socket<'a> {
    sockets: &'a Sockets,
    generation: u32,
    id: i32,
}

impl<'a> Socket<'a> {
    fn call<T>(&self, f: impl FnOnce(&Table) -> Result<T, SocketError>) -> Result<T, SocketError> {
        self.sockets.call(Some(self.generation), f)
    }

    /// Returns the number of the socket in this program.
    pub const fn id(&self) -> i32 {
        self.id
    }

    /// Closes the socket. Other calls end, and new ones fail with [`SocketError::EBADF`].
    pub fn close(&self) -> Result<(), SocketError> {
        self.call(|table| table.close(self.id))
    }

    /// Gives the socket a name, which programs on the computer connect to.
    ///
    /// # Errors
    ///
    /// Without a computer, [`SocketError::EINVAL`] if the socket has a name, and
    /// [`SocketError::EADDRINUSE`] if another one has the same.
    pub fn bind(&self, address: &SocketAddress) -> Result<(), SocketError> {
        self.call(|table| table.bind(self.id, address))
    }

    /// Lets the computer connect. Up to `backlog_count` connections wait for [`Self::accept`].
    pub fn listen(&self, backlog_count: i32) -> Result<(), SocketError> {
        self.call(|table| table.listen(self.id, backlog_count))
    }

    /// Waits for a connection from the computer. Also waits for the computer itself.
    ///
    /// The service does not know the address of the other side, so it is empty.
    ///
    /// # Errors
    ///
    /// - [`SocketError::EINTR`] if the socket closes.
    /// - [`SocketError::EINVAL`] if there is no computer and the socket does not listen.
    /// - [`SocketError::EWOULDBLOCK`] if it must not wait.
    /// - Others if the computer goes away. Then this can be called again.
    pub fn accept(&self) -> Result<(Socket<'a>, SocketAddress), SocketError> {
        let (id, address) = self.call(|table| table.accept(self.id))?;
        Ok((Self { id, ..*self }, address))
    }

    /// Connects to a program on the computer.
    ///
    /// # Errors
    ///
    /// [`SocketError::EADDRNOTAVAIL`] without a computer.
    pub fn connect(&self, address: &SocketAddress) -> Result<(), SocketError> {
        self.call(|table| table.connect(self.id, address))
    }

    #[doc(alias = "Shutdown")]
    pub fn shut_down(&self, how: ShutdownType) -> Result<(), SocketError> {
        self.call(|table| table.shut_down(self.id, how))
    }

    /// Receives data and returns its size, which is zero after the end of the connection.
    ///
    /// Without [`MessageFlags::WAIT_ALL`], this receives at most 0xDFE0 bytes.
    ///
    /// # Errors
    ///
    /// [`SocketError::ENOTCONN`] without a computer.
    pub fn recv(&self, data: &mut [u8], flags: MessageFlags) -> Result<usize, SocketError> {
        self.call(|table| table.recv(self.id, data, flags))
    }

    /// Sends data and returns how much of it the computer took.
    ///
    /// # Errors
    ///
    /// [`SocketError::ENOTCONN`] without a computer.
    pub fn send(&self, data: &[u8], flags: MessageFlags) -> Result<usize, SocketError> {
        self.call(|table| table.send(self.id, data, flags))
    }

    pub fn fcntl(&self, command: FcntlCommand, value: i32) -> Result<i32, SocketError> {
        self.call(|table| table.fcntl(self.id, command, value))
    }

    /// Changes whether calls wait.
    pub fn set_non_blocking(&self, is_non_blocking: bool) -> Result<(), SocketError> {
        let flags = match is_non_blocking {
            true => StatusFlags::NON_BLOCKING,
            false => StatusFlags::empty(),
        };
        self.fcntl(FcntlCommand::SET_FLAGS, flags.bits()).map(drop)
    }
}

impl Drop for Socket<'_> {
    fn drop(&mut self) {
        // It may be closed already.
        let _ = self.close();
    }
}
