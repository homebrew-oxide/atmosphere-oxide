// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The sockets of the service, and the sessions for the calls.

use ams_os::thread::sleep;
use ams_os::{ClearMode, ConditionVariable, KernelEvent, Mutex, expect_success};
use ams_results::Result as SfResult;
use ams_sf::client::NewObject;
use ams_sf::{Connection, Domain, ObjectId, SendProcessId, Session};
use ams_svc::Handle;
use ams_svc_user::OwnedHandle;
use ams_tma::{
    FcntlCommand, HtcsManagerClient, MessageFlags, Name, SESSION_COUNT_MAX, SOCKET_COUNT_MAX,
    ShutdownType, SocketAddress, SocketClient, SocketError,
};
use ams_util::TimeSpan;

type Result<T = ()> = core::result::Result<T, SocketError>;

/// Larger transfers have a channel of their own.
#[doc(alias = "MaximumBufferSizeForSmallTransfer")]
const MAX_SMALL_TRANSFER: usize = 0xDFE0;

/// How many sockets of the service there can be. Those that close are still in use while other
/// threads wait for them.
const MAX_REMOTES: usize = 2 * SOCKET_COUNT_MAX;

/// An object of the service on one of the sessions, for a single call.
struct Object<'a> {
    domain: &'a Domain,
    id: Option<ObjectId>,
}

impl Connection for Object<'_> {
    type Object = Self;

    fn session(&self) -> Handle {
        self.domain.root().session()
    }

    fn object_id(&self) -> Option<ObjectId> {
        self.id
    }

    fn pointer_buffer_size(&self) -> u16 {
        self.domain.root().pointer_buffer_size()
    }

    fn object(&self, object: NewObject) -> Option<Self> {
        match object {
            NewObject::Domain(id) => Some(Self {
                domain: self.domain,
                id: Some(id),
            }),
            NewObject::Session(_) => None,
        }
    }
}

/// A socket that is open.
#[derive(Clone, Copy, Debug)]
struct Entry {
    users: u32,
}

/// The connection to the service.
#[doc(alias = "RemoteManager")]
#[derive(Debug)]
pub(crate) struct Service {
    /// All of them have the same objects.
    domains: [Option<Domain>; SESSION_COUNT_MAX],
    /// A bit for each session that no call uses.
    free: Mutex<u16>,
    released: ConditionVariable,
    remotes: Mutex<[Option<Entry>; MAX_REMOTES]>,
    emulates_disconnection: bool,
    _monitor: Session,
}

impl Service {
    #[doc(alias = "InitializeSessionManager")]
    pub fn new(
        manager: OwnedHandle,
        monitor: OwnedHandle,
        session_count: usize,
        emulates_disconnection: bool,
    ) -> SfResult<Self> {
        let first = Session::new(manager)?.into_domain()?;
        let monitor = Session::new(monitor)?;
        HtcsManagerClient::from(first.root()).register_process_id(SendProcessId)?;
        HtcsManagerClient::from(&monitor).monitor_manager(SendProcessId)?;
        let mut domains = [const { None }; SESSION_COUNT_MAX];
        for domain in &mut domains[1..session_count] {
            *domain = Some(first.try_clone()?);
        }
        domains[0] = Some(first);
        Ok(Self {
            domains,
            free: Mutex::new(((1u32 << session_count) - 1) as u16),
            released: ConditionVariable::new(),
            remotes: Mutex::new([None; _]),
            emulates_disconnection,
            _monitor: monitor,
        })
    }

    /// Runs a command on a free session, and waits until there is one.
    fn call<T>(&self, id: Option<ObjectId>, command: impl FnOnce(Object<'_>) -> T) -> T {
        let mut free = self.free.lock();
        self.released.wait_while(&mut free, |free| *free == 0);
        let index = free.trailing_zeros();
        *free &= !(1 << index);
        drop(free);

        let result = match &self.domains[index as usize] {
            Some(domain) => command(Object {
                id: id.or(domain.root().object_id()),
                domain,
            }),
            None => unreachable!("only sessions that exist are free"),
        };
        *self.free.lock() |= 1 << index;
        self.released.notify_one();
        result
    }

    fn manager<T>(&self, command: impl FnOnce(HtcsManagerClient<Object<'_>>) -> T) -> T {
        self.call(None, |object| command(object.into()))
    }

    /// Keeps a new object. If there are too many, the service closes it.
    fn insert(&self, object: ObjectId) -> Result<Remote<'_>> {
        let mut remotes = self.remotes.lock();
        if let Some(index) = remotes.iter().position(Option::is_none) {
            remotes[index] = Some(Entry { users: 1 });
            return Ok(self.take(RemoteId { index, object }));
        }
        drop(remotes);
        self.close_object(object);
        Err(SocketError::EMFILE)
    }

    /// Returns the socket of [`Remote::keep`].
    pub const fn take(&self, id: RemoteId) -> Remote<'_> {
        Remote { service: self, id }
    }

    /// Returns another reference to a socket that somebody keeps.
    pub fn share(&self, id: RemoteId) -> Remote<'_> {
        if let Some(entry) = &mut self.remotes.lock()[id.index] {
            entry.users += 1;
        }
        self.take(id)
    }

    fn close_object(&self, id: ObjectId) {
        // The service closes the object with the sessions at the latest.
        let _ = self.call(None, |object| object.domain.close_object(id));
    }

    pub fn peer_name_any(&self) -> Name {
        let name = self.manager(|manager| manager.get_peer_name_any());
        name.unwrap_or(Name::ANY)
    }

    pub fn default_host_name(&self) -> Name {
        let name = self.manager(|manager| manager.get_default_host_name());
        name.unwrap_or(Name::DEFAULT_HOST)
    }

    /// Creates a socket, for which there must be a computer.
    #[doc(alias = "CreateSocket")]
    pub fn socket(&self) -> Result<Remote<'_>> {
        let (error, id) = expect_success(self.manager(|manager| {
            let (error, socket) = manager.create_socket(self.emulates_disconnection)?;
            Ok((error, socket.and_then(|it| it.connection().id)))
        }));
        check(error)?;
        self.insert(id.ok_or(SocketError::EUNKNOWN)?)
    }

    /// Waits until a socket is ready, and replaces the lists with those that are.
    ///
    /// Without a timeout, this waits forever.
    pub fn select(
        &self,
        [read, write, exception]: [&mut [i32]; 3],
        timeout: Option<TimeSpan>,
    ) -> Result<usize> {
        let (seconds, microseconds) = match timeout {
            Some(timeout) => (timeout.as_secs(), timeout.as_micros() % 1_000_000),
            None => (-1, -1),
        };
        let id = wait_for_task(self.manager(|manager| {
            manager.start_select(read, write, exception, seconds, microseconds)
        }))?;
        let result = self.manager(|manager| manager.end_select(read, write, exception, id));
        let (error, count) = result.map_err(|_| SocketError::EUNKNOWN)?;
        check(error)?;
        usize::try_from(count).map_err(|_| SocketError::EUNKNOWN)
    }
}

fn check(error: SocketError) -> Result {
    match error {
        SocketError::NONE => Ok(()),
        error => Err(error),
    }
}

/// Turns the results of a simple command into one. The number is negative if there is an error.
fn check_status(result: SfResult<(SocketError, i32)>) -> Result<i32> {
    let (error, value) = result.map_err(|_| SocketError::EUNKNOWN)?;
    check(error)?;
    Ok(value)
}

/// Turns the results of a transfer into the size, which cannot be more than `max`.
fn check_transfer(result: SfResult<(SocketError, i64)>, max: usize) -> Result<usize> {
    let (error, size) = result.map_err(|_| SocketError::EUNKNOWN)?;
    check(error)?;
    match usize::try_from(size) {
        Ok(size) if size <= max => Ok(size),
        Ok(_) => Err(SocketError::EUNKNOWN),
        // The service has no error for this.
        Err(_) => Err(SocketError::ENETDOWN),
    }
}

fn event(handle: Option<OwnedHandle>) -> Option<KernelEvent> {
    handle.map(|handle| KernelEvent::from_handles(Some(handle), None, ClearMode::Manual))
}

/// Gives the computer a little time, so that programs that try again and again do not block others.
fn pause() {
    sleep(TimeSpan::from_millis(1));
}

/// Waits for a task and returns its ID.
fn wait_for_task(started: SfResult<(u32, Option<OwnedHandle>)>) -> Result<u32> {
    let Ok((id, handle)) = started else {
        pause();
        return Err(SocketError::EINTR);
    };
    // Without an event, the next command waits.
    if let Some(event) = event(handle) {
        event.wait();
    }
    Ok(id)
}

/// The place of a [`Remote`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RemoteId {
    index: usize,
    object: ObjectId,
}

/// A socket of the service. It closes when nobody uses it anymore.
#[doc(alias = "RemoteSocket")]
#[derive(Debug)]
pub(crate) struct Remote<'a> {
    service: &'a Service,
    id: RemoteId,
}

impl Drop for Remote<'_> {
    fn drop(&mut self) {
        let mut remotes = self.service.remotes.lock();
        let entry = &mut remotes[self.id.index];
        let users = entry.as_mut().map_or(0, |entry| {
            entry.users -= 1;
            entry.users
        });
        if users == 0 {
            *entry = None;
            drop(remotes);
            self.service.close_object(self.id.object);
        }
    }
}

impl<'a> Remote<'a> {
    pub const fn id(&self) -> RemoteId {
        self.id
    }

    /// Keeps the socket open until [`Service::take`].
    pub fn keep(self) -> RemoteId {
        let id = self.id;
        core::mem::forget(self);
        id
    }

    fn call<T>(&self, command: impl FnOnce(SocketClient<Object<'_>>) -> T) -> T {
        self.service
            .call(Some(self.id.object), |object| command(object.into()))
    }

    /// Closes the socket on the computer, which ends the calls of others.
    pub fn close(&self) {
        // It is gone either way.
        let _ = self.call(|socket| socket.close());
    }

    pub fn connect(&self, address: &SocketAddress) -> Result {
        let address = terminated(address);
        check_status(self.call(|socket| socket.connect(address))).map(drop)
    }

    pub fn bind(&self, address: &SocketAddress) -> Result {
        let address = terminated(address);
        check_status(self.call(|socket| socket.bind(address))).map(drop)
    }

    pub fn listen(&self, backlog_count: i32) -> Result {
        check_status(self.call(|socket| socket.listen(backlog_count))).map(drop)
    }

    pub fn shut_down(&self, how: ShutdownType) -> Result {
        check_status(self.call(|socket| socket.shutdown(how))).map(drop)
    }

    pub fn fcntl(&self, command: FcntlCommand, value: i32) -> Result<i32> {
        check_status(self.call(|socket| socket.fcntl(command, value)))
    }

    pub fn primitive(&self) -> Option<i32> {
        self.call(|socket| socket.get_primitive()).ok()
    }

    pub fn accept(&self) -> Result<(Remote<'a>, SocketAddress)> {
        let result = self.try_accept();
        if result.is_err() {
            pause();
        }
        result
    }

    fn try_accept(&self) -> Result<(Remote<'a>, SocketAddress)> {
        let id = wait_for_task(self.call(|socket| socket.accept_start()))?;
        let (error, socket, address) = self
            .call(|socket| {
                let (error, socket, address) = socket.accept_results(id)?;
                Ok((error, socket.and_then(|it| it.connection().id), address))
            })
            .map_err(|_: ams_results::Error| SocketError::EUNKNOWN)?;
        check(error)?;
        let socket = self.service.insert(socket.ok_or(SocketError::EUNKNOWN)?)?;
        Ok((socket, address))
    }

    pub fn recv(&self, data: &mut [u8], flags: MessageFlags) -> Result<usize> {
        if data.len() > MAX_SMALL_TRANSFER {
            if flags.contains(MessageFlags::WAIT_ALL) {
                return self.recv_large(data, flags);
            }
            return self.recv_small(&mut data[..MAX_SMALL_TRANSFER], flags);
        }
        self.recv_small(data, flags)
    }

    fn recv_small(&self, data: &mut [u8], flags: MessageFlags) -> Result<usize> {
        let size = data.len();
        let id = wait_for_task(self.call(|socket| socket.recv_start(size as i32, flags)))?;
        check_transfer(self.call(|socket| socket.recv_results(data, id)), size)
    }

    #[doc(alias = "recvLarge")]
    fn recv_large(&self, data: &mut [u8], flags: MessageFlags) -> Result<usize> {
        let size = data.len();
        let id = wait_for_task(self.call(|socket| socket.start_recv(size as i64, flags)))?;
        check_transfer(self.call(|socket| socket.end_recv(data, id)), size)
    }

    pub fn send(&self, data: &[u8], flags: MessageFlags) -> Result<usize> {
        if data.len() > MAX_SMALL_TRANSFER {
            return self.send_large(data, flags);
        }
        let id = wait_for_task(self.call(|socket| socket.send_start(data, flags)))?;
        check_transfer(self.call(|socket| socket.send_results(id)), data.len())
    }

    #[doc(alias = "sendLarge")]
    fn send_large(&self, data: &[u8], flags: MessageFlags) -> Result<usize> {
        let started = self.call(|socket| socket.start_send(data.len() as i64, flags));
        let Ok((id, handle, max_size)) = started else {
            pause();
            return Err(SocketError::EINTR);
        };
        let event = event(handle);
        let max_size = usize::try_from(max_size).unwrap_or(0);
        let mut rest = data;
        while !rest.is_empty() {
            let part = &rest[..rest.len().min(max_size)];
            let result = self.call(|socket| socket.continue_send(part, id));
            let Ok((size @ 1.., has_to_wait)) = result else {
                break;
            };
            if has_to_wait && let Some(event) = &event {
                event.wait();
                event.clear();
            }
            rest = rest.get(size as usize..).unwrap_or_default();
        }
        if rest.is_empty()
            && let Some(event) = &event
        {
            event.wait();
        }
        // After an error, the result says what happened.
        check_transfer(self.call(|socket| socket.end_send(id)), data.len())
    }
}

/// Makes sure that the names have a zero at the end.
fn terminated(address: &SocketAddress) -> SocketAddress {
    let terminated = |mut name: Name| {
        name.0[name.0.len() - 1] = 0;
        name
    };
    SocketAddress {
        peer_name: terminated(address.peer_name),
        port_name: terminated(address.port_name),
        ..*address
    }
}
