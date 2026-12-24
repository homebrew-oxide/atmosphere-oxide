// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the console asks the computer for.

use core::sync::atomic::{AtomicI16, Ordering};

use ams_htc::rpc::{
    MAX_BODY_SIZE, MAX_TASKS, Parameters, Request, Response, RpcClient, Sockets, TaskEvent,
    TaskState,
};
use ams_results::htc::{INVALID_SIZE, INVALID_TASK_ID};
use ams_results::{Result, htc, htclow, htcs};
use ams_sf::{InArray, InBuffer, OutArray, OutBuffer, Transfer};
use ams_svc_user::OwnedHandle;
use ams_tma::{
    FcntlCommand, MessageFlags, SOCKET_COUNT_MAX, ShutdownType, SocketAddress, SocketError,
};

use crate::transfer::Transfers;

#[doc(alias = "HtcsProtocol")]
const PROTOCOL: i16 = 5;
#[doc(alias = "HtcsMaxVersion")]
const MAX_VERSION: i16 = 4;

/// The version of the request for a new socket, which finds out what the computer supports.
const FIRST_VERSION: i16 = 3;

/// The kinds of requests.
#[doc(alias = "HtcsPacketType")]
mod kind {
    #[doc(alias = "Receive")]
    pub const RECEIVE_SMALL: u16 = 32;
    #[doc(alias = "Send")]
    pub const SEND_SMALL: u16 = 33;
    pub const SHUTDOWN: u16 = 34;
    pub const CLOSE: u16 = 35;
    pub const CONNECT: u16 = 36;
    pub const LISTEN: u16 = 37;
    pub const ACCEPT: u16 = 38;
    pub const SOCKET: u16 = 39;
    pub const BIND: u16 = 40;
    pub const FCNTL: u16 = 41;
    pub const RECEIVE_LARGE: u16 = 42;
    pub const SEND_LARGE: u16 = 43;
    pub const SELECT: u16 = 44;
}

/// The channel for the data of a [`kind::RECEIVE_LARGE`].
#[doc(alias = "GetReceiveDataChannelId")]
const fn receive_channel(task_id: u32) -> u16 {
    MAX_TASKS as u16 + task_id as u16
}

/// The channel for the data of a [`kind::SEND_LARGE`].
#[doc(alias = "GetSendDataChannelId")]
const fn send_channel(task_id: u32) -> u16 {
    2 * MAX_TASKS as u16 + task_id as u16
}

/// Every answer has an error of the socket first. If there is one, the rest does not count.
type Answer<T> = Result<(SocketError, T)>;

fn error_of(response: &Response<'_>) -> SocketError {
    SocketError(response.params[0] as i32)
}

/// A task with the event for its end.
type Started = (u32, OwnedHandle);

/// The requests for sockets.
#[doc(alias = "HtcsService")]
#[derive(Debug)]
pub(crate) struct Calls {
    pub rpc: RpcClient,
    transfers: &'static Transfers,
    /// The computer can lower it.
    version: AtomicI16,
}

impl Calls {
    pub const fn new(rpc: RpcClient, transfers: &'static Transfers) -> Self {
        Self {
            rpc,
            transfers,
            version: AtomicI16::new(MAX_VERSION),
        }
    }

    fn request(&self, kind: u16, socket: i32) -> Request {
        Request {
            protocol: PROTOCOL,
            version: self.version.load(Ordering::Relaxed),
            kind,
            sockets: Sockets::One(socket),
            ..Default::default()
        }
    }

    /// A request for data in its own channel. Old computers go on with it after the end of a socket.
    fn large_request(&self, kind: u16, socket: i32) -> Request {
        let request = self.request(kind, socket);
        Request {
            event: TaskEvent::Limited,
            outlives_sockets: request.version == FIRST_VERSION,
            notifies_cancellation: true,
            ..request
        }
    }

    /// Does a request without a body.
    fn call(&self, request: &Request, params: Parameters) -> Answer<i64> {
        self.rpc.call(
            request,
            |_, _| Ok(params),
            |response| Ok((error_of(&response), response.params[1])),
        )
    }

    fn start(
        &self,
        request: &Request,
        write: impl FnOnce(u32, &mut [u8]) -> Result<Parameters>,
    ) -> Result<Started> {
        let id = self.rpc.begin(request, write)?;
        Ok((id, self.rpc.take_event(id)?))
    }

    /// Fails if a task is not from this socket.
    #[doc(alias = "VerifyTaskIdWithHandle")]
    fn check_task(&self, id: u32, kind: u16, socket: i32) -> Result {
        match self.rpc.belongs_to(id, kind, socket)? {
            true => Ok(()),
            false => Err(INVALID_TASK_ID),
        }
    }

    #[doc(alias = "CreateSocket")]
    pub fn socket(&self) -> Answer<i32> {
        let request = Request {
            version: FIRST_VERSION,
            sockets: Sockets::None,
            ..self.request(kind::SOCKET, 0)
        };
        self.rpc.call(
            &request,
            |_, _| Ok([0; 5]),
            |response| {
                self.version.fetch_min(response.version, Ordering::Relaxed);
                Ok((error_of(&response), response.params[1] as i32))
            },
        )
    }

    /// Closes a socket and ends the tasks that wait for it.
    #[doc(alias = "DestroySocket")]
    pub fn close(&self, socket: i32) -> Result {
        let request = Request {
            sockets: Sockets::None,
            ..self.request(kind::CLOSE, socket)
        };
        let id = self
            .rpc
            .begin(&request, |_, _| Ok([socket.into(), 0, 0, 0, 0]))?;
        self.rpc.wait(id);
        self.rpc.cancel_socket(socket);
        self.rpc.end(id, kind::CLOSE, |_| Ok(()))
    }

    fn call_with_address(&self, kind: u16, socket: i32, address: &SocketAddress) -> Answer<i64> {
        let SocketAddress {
            family,
            peer_name,
            port_name,
        } = *address;
        if family != SocketAddress::FAMILY || !peer_name.is_valid() || !port_name.is_valid() {
            return Err(htcs::INVALID_ARGUMENT);
        }
        let names = [peer_name, port_name];
        let names: &[u8] = bytemuck::cast_slice(&names);
        let request = Request {
            body_size: names.len(),
            ..self.request(kind, socket)
        };
        self.rpc.call(
            &request,
            |_, body| {
                body.copy_from_slice(names);
                Ok([socket.into(), 0, 0, 0, 0])
            },
            |response| Ok((error_of(&response), 0)),
        )
    }

    pub fn connect(&self, socket: i32, address: &SocketAddress) -> Answer<i64> {
        self.call_with_address(kind::CONNECT, socket, address)
    }

    pub fn bind(&self, socket: i32, address: &SocketAddress) -> Answer<i64> {
        self.call_with_address(kind::BIND, socket, address)
    }

    pub fn listen(&self, socket: i32, backlog_count: i32) -> Answer<i64> {
        let request = self.request(kind::LISTEN, socket);
        self.call(&request, [socket.into(), backlog_count.into(), 0, 0, 0])
    }

    pub fn shut_down(&self, socket: i32, how: ShutdownType) -> Answer<i64> {
        let request = self.request(kind::SHUTDOWN, socket);
        self.call(&request, [socket.into(), how.0.into(), 0, 0, 0])
    }

    pub fn fcntl(&self, socket: i32, command: FcntlCommand, value: i32) -> Answer<i64> {
        let request = self.request(kind::FCNTL, socket);
        let params = [socket.into(), command.0.into(), value.into(), 0, 0];
        self.call(&request, params)
    }

    pub fn accept_start(&self, socket: i32) -> Result<Started> {
        let request = Request {
            event: TaskEvent::Limited,
            ..self.request(kind::ACCEPT, socket)
        };
        self.start(&request, |_, _| Ok([socket.into(), 0, 0, 0, 0]))
    }

    /// Returns the new socket.
    pub fn accept_results(&self, id: u32, socket: i32) -> Answer<i32> {
        if !self.rpc.belongs_to(id, kind::ACCEPT, socket)? {
            return Err(htcs::INVALID_SERVER_HANDLE);
        }
        self.rpc.wait(id);
        self.rpc.end(id, kind::ACCEPT, |response| {
            Ok((error_of(&response), response.params[1] as i32))
        })
    }

    pub fn receive_small_start(
        &self,
        size: i64,
        socket: i32,
        flags: MessageFlags,
    ) -> Result<Started> {
        let request = Request {
            max_response_size: usize::try_from(size).unwrap_or(0).min(MAX_BODY_SIZE),
            event: TaskEvent::Limited,
            ..self.request(kind::RECEIVE_SMALL, socket)
        };
        self.start(&request, |_, _| {
            Ok([socket.into(), size, flags.bits().into(), 0, 0])
        })
    }

    pub fn receive_small_results<M: Transfer>(
        &self,
        mut out: OutBuffer<'_, M>,
        id: u32,
        socket: i32,
    ) -> Answer<i64> {
        self.check_task(id, kind::RECEIVE_SMALL, socket)?;
        self.rpc.wait(id);
        self.rpc.end(id, kind::RECEIVE_SMALL, |response| {
            let body = response.body?;
            if body.len() > out.len() {
                return Err(htcs::INVALID_ARGUMENT);
            }
            out.copy_from(body);
            Ok((error_of(&response), body.len() as i64))
        })
    }

    /// Sends the data with the request.
    #[doc(alias = "SendSmallContinue")]
    pub fn send_small_start<M: Transfer>(
        &self,
        data: InBuffer<'_, M>,
        socket: i32,
        flags: MessageFlags,
    ) -> Result<Started> {
        let size = data.len();
        let request = Request {
            body_size: size,
            event: TaskEvent::Limited,
            ..self.request(kind::SEND_SMALL, socket)
        };
        self.start(&request, |_, body| {
            data.copy_to(body);
            Ok([socket.into(), size as i64, flags.bits().into(), 0, 0])
        })
    }

    pub fn send_small_results(&self, id: u32, socket: i32) -> Answer<i64> {
        self.check_task(id, kind::SEND_SMALL, socket)?;
        self.rpc.wait(id);
        self.rpc.end(id, kind::SEND_SMALL, |response| {
            Ok((error_of(&response), response.request.len() as i64))
        })
    }

    pub fn send_start(&self, size: i64, socket: i32, flags: MessageFlags) -> Result<Started> {
        let request = self.large_request(kind::SEND_LARGE, socket);
        self.start(&request, |id, _| {
            let channel = send_channel(id).into();
            Ok([socket.into(), size, flags.bits().into(), channel, 0])
        })
    }

    /// Waits until the computer is ready and sends the data.
    pub fn send_continue<M: Transfer>(
        &self,
        data: InBuffer<'_, M>,
        id: u32,
        socket: i32,
    ) -> Result<i64> {
        self.check_task(id, kind::SEND_LARGE, socket)?;
        match self.rpc.wait_notification(id).ok_or(INVALID_TASK_ID)? {
            TaskState::Completed => return Err(htcs::COMPLETED),
            TaskState::Cancelled(_) => return Err(htcs::CANCELLED),
            TaskState::Started | TaskState::Notified => {}
        }
        if !data.is_empty() {
            self.transfers
                .send(self.rpc.manager(), send_channel(id), data)?;
        }
        Ok(data.len() as i64)
    }

    pub fn send_results(&self, id: u32, socket: i32) -> Answer<i64> {
        self.check_task(id, kind::SEND_LARGE, socket)?;
        self.rpc.wait(id);
        self.rpc.end(id, kind::SEND_LARGE, |response| {
            Ok((error_of(&response), response.params[1]))
        })
    }

    pub fn receive_start(&self, size: i64, socket: i32, flags: MessageFlags) -> Result<Started> {
        let request = self.large_request(kind::RECEIVE_LARGE, socket);
        self.start(&request, |id, _| {
            let channel = receive_channel(id).into();
            Ok([socket.into(), size, flags.bits().into(), channel, 0])
        })
    }

    /// Waits for the answer and receives the data.
    pub fn receive_results<M: Transfer>(
        &self,
        out: OutBuffer<'_, M>,
        id: u32,
        socket: i32,
    ) -> Answer<i64> {
        self.check_task(id, kind::RECEIVE_LARGE, socket)?;
        self.rpc.wait(id);
        let answer = self.rpc.peek(id, kind::RECEIVE_LARGE, |response| {
            (error_of(&response), response.params[1])
        });
        let received = match answer {
            Ok((SocketError::NONE, size)) => {
                let size = usize::try_from(size).ok().filter(|size| *size <= out.len());
                let size = size.ok_or(htcs::INVALID_ARGUMENT)?;
                self.receive_data(out, id, size)
            }
            _ => Ok(()),
        };
        if received == Err(htclow::CHANNEL_ALREADY_EXIST) {
            // Another thread is on it, and it still needs the task.
            return Err(htclow::CHANNEL_ALREADY_EXIST);
        }
        let answer = self.rpc.end(id, kind::RECEIVE_LARGE, |response| {
            Ok((error_of(&response), response.params[1]))
        })?;
        // The computer promised the data, so it only stops with the connection. The task may not know
        // that yet.
        received.map_err(|_| htc::CANCELLED)?;
        Ok(answer)
    }

    fn receive_data<M: Transfer>(&self, out: OutBuffer<'_, M>, id: u32, size: usize) -> Result {
        if size == 0 {
            return Ok(());
        }
        let start = || self.rpc.notify(id);
        self.transfers
            .receive(self.rpc.manager(), receive_channel(id), out, size, start)
    }

    #[doc(alias = "Receive")]
    pub fn receive<M: Transfer>(
        &self,
        out: OutBuffer<'_, M>,
        socket: i32,
        flags: MessageFlags,
    ) -> Answer<i64> {
        let (id, _event) = self.receive_start(out.len() as i64, socket, flags)?;
        self.receive_results(out, id, socket)
    }

    #[doc(alias = "Send")]
    pub fn send<M: Transfer>(
        &self,
        data: InBuffer<'_, M>,
        socket: i32,
        flags: MessageFlags,
    ) -> Answer<i64> {
        let (id, _event) = self.send_start(data.len() as i64, socket, flags)?;
        // The task knows what went wrong.
        let _ = self.send_continue(data, id, socket);
        self.send_results(id, socket)
    }

    /// Starts to wait for sockets that can be read, that can be written, or that have an exception.
    ///
    /// A negative timeout means forever.
    pub fn select_start(
        &self,
        sockets: [InArray<'_, i32>; 3],
        seconds: i64,
        microseconds: i64,
    ) -> Result<Started> {
        let counts = sockets.each_ref().map(InArray::len);
        if counts.iter().any(|count| *count > SOCKET_COUNT_MAX) {
            return Err(htcs::INVALID_ARGUMENT);
        }
        let request = Request {
            body_size: counts.iter().sum::<usize>() * size_of::<i32>(),
            max_response_size: 3 * SOCKET_COUNT_MAX * size_of::<i32>(),
            event: TaskEvent::Limited,
            sockets: Sockets::InBody,
            ..self.request(kind::SELECT, 0)
        };
        let (id, event) = self.start(&request, |_, body| {
            let (body, _) = body.as_chunks_mut();
            let sockets = sockets.iter().flat_map(InArray::iter);
            for (bytes, socket) in body.iter_mut().zip(sockets) {
                *bytes = i32::to_ne_bytes(socket);
            }
            let [read, write, exception] = counts.map(|count| count as i64);
            Ok([read, write, exception, seconds, microseconds])
        })?;
        if let Some(TaskState::Cancelled(_)) = self.rpc.state(id) {
            // The error is known already.
            let _ = self.rpc.end(id, kind::SELECT, |_| Ok(()));
            return Err(htcs::CANCELLED);
        }
        Ok((id, event))
    }

    /// Writes the sockets that are ready, and zeros behind them. Returns how many there are.
    ///
    /// If there are none, or there is an error, `out` gets the sockets of the request.
    #[doc(alias = "SelectEnd")]
    pub fn select_results(&self, mut out: [OutArray<'_, i32>; 3], id: u32) -> Answer<i32> {
        self.rpc.wait(id);
        let (error, is_empty, counts, sockets) = self.rpc.end(id, kind::SELECT, |response| {
            let error = error_of(&response);
            let (ready, _) = response.body?.as_chunks();
            let counts = counts_of(&response.params[1..4])?;
            if counts.iter().sum::<usize>() != ready.len() {
                return Err(INVALID_SIZE);
            }
            let is_empty = error == SocketError::NONE && ready.is_empty();
            let (counts, list) = if error == SocketError::NONE && !is_empty {
                (counts, ready)
            } else {
                let (asked, _) = response.request.as_chunks();
                (counts_of(&response.request_params[..3])?, asked)
            };
            let mut sockets = [0; 3 * SOCKET_COUNT_MAX];
            for (socket, bytes) in sockets.iter_mut().zip(list) {
                *socket = i32::from_ne_bytes(*bytes);
            }
            Ok((error, is_empty, counts, sockets))
        })?;

        let mut rest = &sockets[..];
        let mut ready = 0;
        for (out, count) in out.iter_mut().zip(counts) {
            let (own, others) = rest.split_at(count);
            rest = others;
            for index in 0..out.len() {
                out.set(index, own.get(index).unwrap_or(&0));
            }
            ready += own.iter().filter(|socket| **socket != 0).count();
        }
        Ok((error, if is_empty { 0 } else { ready as i32 }))
    }
}

/// Reads the sizes of the three lists of sockets in a [`kind::SELECT`].
fn counts_of(params: &[i64]) -> Result<[usize; 3]> {
    let mut counts = [0; 3];
    for (count, param) in counts.iter_mut().zip(params) {
        *count = usize::try_from(*param)
            .ok()
            .filter(|count| *count <= SOCKET_COUNT_MAX)
            .ok_or(INVALID_SIZE)?;
    }
    Ok(counts)
}
