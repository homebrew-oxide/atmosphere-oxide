// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The objects for the clients of the service.

use ams_os::TransferMemory;
use ams_results::{Error, htc, htclow, htcs, sf, tma};
use ams_sf::{
    ClientProcessId, CopyHandle, InArray, InAutoSelectBuffer, InBuffer,
    InNonSecureAutoSelectBuffer, Object, OutArray, OutAutoSelectBuffer, OutBuffer, OutCopyHandle,
    Result, ServerManager,
};
use ams_sm::ServiceName;
use ams_svc::MemoryPermission;
use ams_svc_user::OwnedHandle;
use ams_tma::{
    FcntlCommand, IHtcsManager, ISocket, MessageFlags, Name, ShutdownType, SocketAddress,
    SocketError,
};

use crate::error::socket_error;
use crate::service::HtcsService;

pub const SERVICE_NAME: ServiceName = ServiceName::new("htcs");

/// How many sessions the port of the service has.
pub const MAX_SESSIONS: usize = 63;

/// A server with the limits of the service.
pub type HtcsServer = ServerManager<1, MAX_SESSIONS, 0x80, 0x10, 100>;

/// The first result of commands for old programs, which no server has anymore.
const REMOVED: Error = sf::NOT_SUPPORTED;

/// Turns an answer of the computer into the results of a command. `failed` is the second one if
/// there is an error.
fn flatten<T>(
    answer: Result<(SocketError, T)>,
    failed: T,
    convert: impl FnOnce(Error) -> SocketError,
) -> (SocketError, T) {
    match answer {
        Ok((SocketError::NONE, value)) => (SocketError::NONE, value),
        Ok((error, _)) => (error, failed),
        Err(error) => (convert(error), failed),
    }
}

/// Like [`flatten`], for commands that only succeed or fail.
fn status(answer: Result<(SocketError, i64)>) -> (SocketError, i32) {
    let (error, value) = flatten(answer.map(|(error, _)| (error, 0)), -1, socket_error);
    (error, value)
}

/// The end of the connection interrupts what is running.
fn interrupted(error: Error) -> SocketError {
    match error {
        htc::TASK_QUEUE_NOT_AVAILABLE => SocketError::EINTR,
        _ => socket_error(error),
    }
}

fn started((id, event): (u32, OwnedHandle)) -> (u32, OutCopyHandle) {
    (id, event.into())
}

/// The object of the service.
#[doc(alias = "ManagerServiceObject")]
#[derive(Debug)]
pub struct HtcsManager {
    service: &'static HtcsService,
}

impl HtcsManager {
    pub const fn new(service: &'static HtcsService) -> Self {
        Self { service }
    }
}

/// Creates the object for a new socket of the computer.
fn socket_object(
    service: &'static HtcsService,
    (error, id): (SocketError, i32),
) -> (SocketError, Option<Object<dyn ISocket>>) {
    if error != SocketError::NONE {
        return (error, None);
    }
    // This closes the socket if there is no room for it.
    match service.memory.sockets.insert(Socket { service, id }) {
        Some(socket) => (SocketError::NONE, Some(socket)),
        None => (SocketError::EMFILE, None),
    }
}

impl IHtcsManager for HtcsManager {
    fn socket(&self) -> Result<(SocketError, i32)> {
        Err(REMOVED)
    }

    fn close(&self, _: i32) -> Result<(SocketError, i32)> {
        Err(REMOVED)
    }

    fn connect(&self, _: i32, _: SocketAddress) -> Result<(SocketError, i32)> {
        Err(REMOVED)
    }

    fn bind(&self, _: i32, _: SocketAddress) -> Result<(SocketError, i32)> {
        Err(REMOVED)
    }

    fn listen(&self, _: i32, _: i32) -> Result<(SocketError, i32)> {
        Err(REMOVED)
    }

    fn accept(&self, _: i32) -> Result<(SocketError, i32, SocketAddress)> {
        Err(REMOVED)
    }

    fn recv(&self, _: OutBuffer<'_>, _: i32, _: MessageFlags) -> Result<(SocketError, i64)> {
        Err(REMOVED)
    }

    fn send(&self, _: i32, _: InBuffer<'_>, _: MessageFlags) -> Result<(SocketError, i64)> {
        Err(REMOVED)
    }

    fn shutdown(&self, _: i32, _: ShutdownType) -> Result<(SocketError, i32)> {
        Err(REMOVED)
    }

    fn fcntl(&self, _: i32, _: FcntlCommand, _: i32) -> Result<(SocketError, i32)> {
        Err(REMOVED)
    }

    fn get_peer_name_any(&self) -> Result<Name> {
        Ok(Name::ANY)
    }

    fn get_default_host_name(&self) -> Result<Name> {
        Ok(Name::DEFAULT_HOST)
    }

    fn create_socket_old(&self) -> Result<(SocketError, Option<Object<dyn ISocket>>)> {
        self.create_socket(false)
    }

    /// Like upstream, this ignores the flag. The sockets end with the connection either way.
    fn create_socket(&self, _: bool) -> Result<(SocketError, Option<Object<dyn ISocket>>)> {
        let answer = flatten(self.service.calls.socket(), -1, socket_error);
        Ok(socket_object(self.service, answer))
    }

    fn register_process_id(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn monitor_manager(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn start_select(
        &self,
        read_handles: InArray<'_, i32>,
        write_handles: InArray<'_, i32>,
        exception_handles: InArray<'_, i32>,
        tv_sec: i64,
        tv_usec: i64,
    ) -> Result<(u32, OutCopyHandle)> {
        let handles = [read_handles, write_handles, exception_handles];
        match self.service.calls.select_start(handles, tv_sec, tv_usec) {
            Err(htc::TASK_CANCELLED) => Err(tma::UNKNOWN),
            result => result.map(started),
        }
    }

    fn end_select(
        &self,
        read_handles: OutArray<'_, i32>,
        write_handles: OutArray<'_, i32>,
        exception_handles: OutArray<'_, i32>,
        task_id: u32,
    ) -> Result<(SocketError, i32)> {
        let handles = [read_handles, write_handles, exception_handles];
        let answer = self.service.calls.select_results(handles, task_id);
        Ok(flatten(answer, -1, |_| SocketError::EUNKNOWN))
    }
}

/// A socket, which closes with the object.
#[doc(alias = "SocketServiceObject")]
#[derive(Debug)]
pub(crate) struct Socket {
    service: &'static HtcsService,
    id: i32,
}

impl Drop for Socket {
    fn drop(&mut self) {
        // Nobody is left to learn about an error.
        let _ = self.service.calls.close(self.id);
    }
}

impl ISocket for Socket {
    fn close(&self) -> Result<(SocketError, i32)> {
        let result = self.service.calls.close(self.id);
        Ok(status(result.map(|()| (SocketError::NONE, 0))))
    }

    fn connect(&self, address: SocketAddress) -> Result<(SocketError, i32)> {
        Ok(status(self.service.calls.connect(self.id, &address)))
    }

    fn bind(&self, address: SocketAddress) -> Result<(SocketError, i32)> {
        Ok(status(self.service.calls.bind(self.id, &address)))
    }

    fn listen(&self, backlog_count: i32) -> Result<(SocketError, i32)> {
        Ok(status(self.service.calls.listen(self.id, backlog_count)))
    }

    fn accept(&self) -> Result<(SocketError, Option<Object<dyn ISocket>>, SocketAddress)> {
        Err(REMOVED)
    }

    fn recv(
        &self,
        buffer: OutAutoSelectBuffer<'_>,
        flags: MessageFlags,
    ) -> Result<(SocketError, i64)> {
        let answer = self.service.calls.receive(buffer, self.id, flags);
        Ok(flatten(answer, -1, socket_error))
    }

    fn send(
        &self,
        buffer: InAutoSelectBuffer<'_>,
        flags: MessageFlags,
    ) -> Result<(SocketError, i64)> {
        let answer = self.service.calls.send(buffer, self.id, flags);
        Ok(flatten(answer, -1, socket_error))
    }

    fn shutdown(&self, how: ShutdownType) -> Result<(SocketError, i32)> {
        let answer = match self.service.calls.shut_down(self.id, how) {
            Err(htcs::INVALID_HANDLE) => Ok((SocketError::ENOTCONN, 0)),
            answer => answer,
        };
        Ok(status(answer))
    }

    /// Unlike the others, this returns the number of the computer even if there is an error.
    fn fcntl(&self, command: FcntlCommand, value: i32) -> Result<(SocketError, i32)> {
        Ok(match self.service.calls.fcntl(self.id, command, value) {
            Ok((error, value)) => (error, value as i32),
            Err(error) => (socket_error(error), -1),
        })
    }

    fn accept_start(&self) -> Result<(u32, OutCopyHandle)> {
        self.service.calls.accept_start(self.id).map(started)
    }

    /// Like upstream, this does not know the address of the other side.
    fn accept_results(
        &self,
        task_id: u32,
    ) -> Result<(SocketError, Option<Object<dyn ISocket>>, SocketAddress)> {
        let answer = self.service.calls.accept_results(task_id, self.id);
        let answer = flatten(answer, -1, |error| match error {
            htc::CANCELLED => SocketError::ENETDOWN,
            error => interrupted(error),
        });
        let (error, socket) = socket_object(self.service, answer);
        Ok((error, socket, SocketAddress::default()))
    }

    fn recv_start(&self, mem_size: i32, flags: MessageFlags) -> Result<(u32, OutCopyHandle)> {
        let calls = &self.service.calls;
        calls
            .receive_small_start(mem_size.into(), self.id, flags)
            .map(started)
    }

    fn recv_results(
        &self,
        buffer: OutAutoSelectBuffer<'_>,
        task_id: u32,
    ) -> Result<(SocketError, i64)> {
        let calls = &self.service.calls;
        let answer = calls.receive_small_results(buffer, task_id, self.id);
        Ok(flatten(answer, -1, interrupted))
    }

    /// Like upstream, this only checks that there is such memory. The data goes to the buffer of
    /// [`Self::recv_results`].
    fn recv_large_start(
        &self,
        unaligned_size_start: i32,
        unaligned_size_end: i32,
        aligned_size: i64,
        mem_handle: CopyHandle,
        flags: MessageFlags,
    ) -> Result<(u32, OutCopyHandle)> {
        let memory_size = usize::try_from(aligned_size).map_err(|_| htcs::INVALID_SIZE)?;
        let handle = mem_handle.0.ok_or(ams_results::svc::INVALID_HANDLE)?;
        let mut memory = TransferMemory::from_handle(handle, memory_size);
        memory.map(MemoryPermission::NONE)?;
        let size = aligned_size
            .checked_add(unaligned_size_start.into())
            .and_then(|size| size.checked_add(unaligned_size_end.into()))
            .ok_or(htcs::INVALID_SIZE)?;
        let calls = &self.service.calls;
        calls.receive_small_start(size, self.id, flags).map(started)
    }

    fn send_start_old(
        &self,
        buffer: InAutoSelectBuffer<'_>,
        flags: MessageFlags,
    ) -> Result<(u32, OutCopyHandle)> {
        let calls = &self.service.calls;
        calls.send_small_start(buffer, self.id, flags).map(started)
    }

    fn send_large_start(
        &self,
        _: InAutoSelectBuffer<'_>,
        _: InAutoSelectBuffer<'_>,
        _: CopyHandle,
        _: i64,
        _: MessageFlags,
    ) -> Result<(u32, OutCopyHandle)> {
        Err(REMOVED)
    }

    fn send_results(&self, task_id: u32) -> Result<(SocketError, i64)> {
        let answer = self.service.calls.send_small_results(task_id, self.id);
        Ok(flatten(answer, -1, interrupted))
    }

    fn start_send(&self, size: i64, flags: MessageFlags) -> Result<(u32, OutCopyHandle, i64)> {
        let (id, event) = self.service.calls.send_start(size, self.id, flags)?;
        Ok((id, event.into(), size))
    }

    fn continue_send_old(
        &self,
        buffer: InAutoSelectBuffer<'_>,
        task_id: u32,
    ) -> Result<(i64, bool)> {
        self.continue_send_any(buffer, task_id)
    }

    fn end_send(&self, task_id: u32) -> Result<(SocketError, i64)> {
        let answer = self.service.calls.send_results(task_id, self.id);
        Ok(flatten(answer, -1, interrupted))
    }

    fn start_recv(&self, size: i64, flags: MessageFlags) -> Result<(u32, OutCopyHandle)> {
        let calls = &self.service.calls;
        calls.receive_start(size, self.id, flags).map(started)
    }

    /// A lost connection looks like a success, but with a negative size.
    fn end_recv(
        &self,
        buffer: OutAutoSelectBuffer<'_>,
        task_id: u32,
    ) -> Result<(SocketError, i64)> {
        let answer = self.service.calls.receive_results(buffer, task_id, self.id);
        Ok(flatten(answer, -1, |error| match error {
            htc::CANCELLED | htc::TASK_QUEUE_NOT_AVAILABLE => SocketError::NONE,
            error => socket_error(error),
        }))
    }

    fn send_start(
        &self,
        buffer: InNonSecureAutoSelectBuffer<'_>,
        flags: MessageFlags,
    ) -> Result<(u32, OutCopyHandle)> {
        let calls = &self.service.calls;
        calls.send_small_start(buffer, self.id, flags).map(started)
    }

    fn continue_send(
        &self,
        buffer: InNonSecureAutoSelectBuffer<'_>,
        task_id: u32,
    ) -> Result<(i64, bool)> {
        self.continue_send_any(buffer, task_id)
    }

    fn get_primitive(&self) -> Result<i32> {
        Ok(self.id)
    }
}

impl Socket {
    /// Clients never have to wait after this.
    fn continue_send_any<M: ams_sf::Transfer>(
        &self,
        buffer: InBuffer<'_, M>,
        task_id: u32,
    ) -> Result<(i64, bool)> {
        match self.service.calls.send_continue(buffer, task_id, self.id) {
            Ok(size) => Ok((size, false)),
            Err(htclow::INVALID_CHANNEL_STATE | htc::TASK_CANCELLED) => Err(tma::UNKNOWN),
            Err(error) => Err(error),
        }
    }
}
