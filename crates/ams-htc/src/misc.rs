// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_htclow::{Buffers, Channel, ChannelKey, Manager, ModuleId};
use ams_mem::StaticMemory;
use ams_os::thread::{JoinHandle, ThreadStorage, system};
use ams_os::{ClearMode, Event, Mutex, expect_success};
use ams_results::htc::{
    CONNECTION_FAILURE, INVALID_CATEGORY, INVALID_SIZE, NOT_ENOUGH_BUFFER, NOT_FOUND, UNKNOWN,
};
use ams_results::{Error, Result};
use ams_sf::{InBuffer, OutBuffer};
use ams_svc_user::OwnedHandle;
use bytemuck::Zeroable;

use crate::channel::{keep_connected, receive_all};
use crate::observer::{Observer, Part};
use crate::rpc::{Category, Header, Request, RpcClient, RpcMemory, TaskEvent, TaskTable};

#[doc(alias = "HtcmiscClientChannelId")]
const CLIENT_CHANNEL: ChannelKey = ChannelKey::new(ModuleId::HTCMISC, 1);
#[doc(alias = "HtcmiscServerChannelId")]
const SERVER_CHANNEL: ChannelKey = ChannelKey::new(ModuleId::HTCMISC, 2);

#[doc(alias = "HtcmiscProtocol")]
const PROTOCOL: i16 = 4;
#[doc(alias = "HtcmiscMaxVersion")]
const VERSION: i16 = 2;

const STACK_SIZE: usize = 0x4000;

/// The size of the buffer for requests of the computer, for each direction.
const SERVER_BUFFER_SIZE: usize = 0x1000;

/// The size of the largest request of the computer.
const SERVER_PACKET_SIZE: usize = 0x400;

/// One more than the length of the longest name.
const MAX_NAME_SIZE: usize = 0x800;

/// One more than the length of the longest value.
const MAX_VALUE_SIZE: usize = 0x8000;

/// One more than the length of the longest command.
const MAX_COMMAND_SIZE: usize = 0x2000;

/// The kinds of packets. The computer does not get all of them from the console.
#[doc(alias = "HtcmiscPacketType")]
#[allow(dead_code, reason = "this is the whole protocol")]
mod kind {
    pub const GET_MAX_PROTOCOL_VERSION: u16 = 0;
    pub const SET_PROTOCOL_VERSION: u16 = 1;
    pub const GET_ENVIRONMENT_VARIABLE: u16 = 16;
    pub const GET_ENVIRONMENT_VARIABLE_LENGTH: u16 = 17;
    pub const SET_TARGET_STATUS: u16 = 18;
    pub const RUN_ON_HOST: u16 = 19;
    pub const GET_WORKING_DIRECTORY: u16 = 20;
    pub const GET_WORKING_DIRECTORY_SIZE: u16 = 21;
    pub const SET_TARGET_NAME: u16 = 22;
}

/// Turns the first parameter of an answer into a result.
#[doc(alias = "HtcmiscResult")]
fn check_result(value: i64) -> Result {
    match value {
        0 => Ok(()),
        2 => Err(CONNECTION_FAILURE),
        3 => Err(NOT_FOUND),
        _ => Err(UNKNOWN),
    }
}

/// The buffers and stacks of a [`Misc`]. It is separate, because all of it is zero at the start.
pub struct MiscMemory {
    client: RpcMemory,
    server: StaticMemory<{ 2 * SERVER_BUFFER_SIZE }>,
    client_thread: ThreadStorage<STACK_SIZE>,
    server_thread: ThreadStorage<STACK_SIZE>,
    receive_thread: ThreadStorage<STACK_SIZE>,
}

impl MiscMemory {
    /// This is for a `static`. It is too large for a stack.
    #[expect(clippy::large_unopt_stack_frames, clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            client: RpcMemory::new(),
            server: StaticMemory::new(),
            client_thread: ThreadStorage::new(),
            server_thread: ThreadStorage::new(),
            receive_thread: ThreadStorage::new(),
        }
    }
}

impl fmt::Debug for MiscMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MiscMemory").finish_non_exhaustive()
    }
}

/// Reads variables of the computer and runs commands there.
#[doc(alias = "HtcmiscImpl")]
pub struct Misc {
    client: RpcClient,
    memory: &'static MiscMemory,
    observer: &'static Observer,
    cancel: Event,
    threads: Mutex<[Option<JoinHandle>; 2]>,
    server_buffers: Mutex<Option<Buffers>>,
    receiver: Mutex<Option<JoinHandle>>,
}

impl Misc {
    pub const fn new(
        manager: &'static Manager,
        tasks: &'static TaskTable,
        memory: &'static MiscMemory,
        observer: &'static Observer,
    ) -> Self {
        Self {
            client: RpcClient::new(manager, CLIENT_CHANNEL, tasks, &memory.client),
            memory,
            observer,
            cancel: Event::new(false, ClearMode::Manual),
            threads: Mutex::new([const { None }; _]),
            server_buffers: Mutex::new(None),
            receiver: Mutex::new(None),
        }
    }

    /// Starts the threads that wait for a computer.
    pub fn start(&'static self) {
        self.cancel.clear();
        let MiscMemory {
            client_thread,
            server_thread,
            ..
        } = self.memory;
        let options = system::HTC_HTCMISC.options();
        let client = client_thread.spawn(&options, || {
            self.client.run(&self.cancel, |is_connected| {
                self.observer.set_connected(Part::Requests, is_connected);
            });
        });
        let server = server_thread.spawn(&options, || self.run_server());
        *self.threads.lock() = [Some(expect_success(client)), Some(expect_success(server))];
    }

    /// Ends the connection and the threads.
    #[doc(alias = "Cancel")]
    pub fn stop(&self) {
        self.cancel.signal();
        for thread in self.threads.lock().iter_mut() {
            if let Some(thread) = thread.take() {
                thread.join();
            }
        }
    }

    /// Writes the value of a variable to `out` and returns its size. Both have a zero at the end.
    ///
    /// # Errors
    ///
    /// - [`NOT_FOUND`] if there is no such variable.
    /// - [`NOT_ENOUGH_BUFFER`] if `out` is too small.
    /// - [`UNKNOWN`] if the name is too long, or has a zero that is not at the end.
    /// - The errors of [`RpcClient::end`].
    pub fn environment_variable(
        &self,
        name: InBuffer<'_>,
        mut out: OutBuffer<'_>,
    ) -> Result<usize> {
        self.variable_request(
            kind::GET_ENVIRONMENT_VARIABLE,
            name,
            MAX_VALUE_SIZE - 1,
            |value| {
                let len = value.iter().position(|byte| *byte == 0);
                let text = &value[..len.unwrap_or(value.len())];
                if text.len() >= out.len() {
                    return Err(NOT_ENOUGH_BUFFER);
                }
                out.copy_from(text);
                out.write(text.len(), &0u8);
                Ok(value.len() + 1)
            },
        )
    }

    /// Returns the size of the value of a variable, with a zero at the end.
    ///
    /// # Errors
    ///
    /// Like [`Self::environment_variable`].
    pub fn environment_variable_length(&self, name: InBuffer<'_>) -> Result<usize> {
        self.variable_request(
            kind::GET_ENVIRONMENT_VARIABLE_LENGTH,
            name,
            size_of::<i64>(),
            |size| {
                let size = size.try_into().map_err(|_| UNKNOWN)?;
                usize::try_from(i64::from_le_bytes(size)).map_err(|_| UNKNOWN)
            },
        )
    }

    fn variable_request<R>(
        &self,
        kind: u16,
        name: InBuffer<'_>,
        max_response_size: usize,
        read: impl FnOnce(&[u8]) -> Result<R>,
    ) -> Result<R> {
        let mut buffer = [0; MAX_NAME_SIZE];
        let size = name.copy_to(&mut buffer);
        let len = buffer.iter().position(|byte| *byte == 0).unwrap_or(size);
        let is_valid = len < MAX_NAME_SIZE && (len == name.len() || len + 1 == name.len());
        let request = Request {
            protocol: PROTOCOL,
            version: VERSION,
            kind,
            body_size: len,
            max_response_size,
            ..Default::default()
        };
        self.client.call(
            &request,
            |_, body| match is_valid {
                true => {
                    body.copy_from_slice(&buffer[..len]);
                    Ok([0; 5])
                }
                false => Err(UNKNOWN),
            },
            |response| {
                let body = response.body.map_err(|_| UNKNOWN)?;
                check_result(response.params[0])?;
                read(body)
            },
        )
    }

    /// Starts a command on the computer.
    ///
    /// Returns an ID for [`Self::run_on_host_end`], and an event for the end of the command.
    ///
    /// # Errors
    ///
    /// - [`NOT_ENOUGH_BUFFER`] if the command is too long.
    /// - The errors of [`RpcClient::begin`].
    pub fn run_on_host_begin(&self, command: InBuffer<'_>) -> Result<(u32, OwnedHandle)> {
        let request = Request {
            protocol: PROTOCOL,
            version: VERSION,
            kind: kind::RUN_ON_HOST,
            body_size: command.len().min(MAX_COMMAND_SIZE),
            event: TaskEvent::Unlimited,
            ..Default::default()
        };
        let id = self.client.begin(&request, |_, body| {
            if body.len() == MAX_COMMAND_SIZE {
                return Err(NOT_ENOUGH_BUFFER);
            }
            command.copy_to(body);
            Ok([0; 5])
        })?;
        Ok((id, self.client.take_event(id)?))
    }

    /// Returns the result of a command that has ended.
    ///
    /// # Errors
    ///
    /// The errors of [`RpcClient::end`].
    pub fn run_on_host_end(&self, id: u32) -> Result<i32> {
        self.client.end(id, kind::RUN_ON_HOST, |response| {
            Ok(response.params[0] as i32)
        })
    }

    #[doc(alias = "ServerThread")]
    fn run_server(&'static self) {
        let buffers = self.server_buffers.lock().take().unwrap_or_else(|| {
            let (receive, send) = self.memory.server.take().split_at_mut(SERVER_BUFFER_SIZE);
            Buffers { receive, send }
        });
        let start = |channel: Channel<'static>| {
            let options = system::HTC_HTCMISC_RECEIVE.options();
            let thread = self.memory.receive_thread.spawn(&options, move || {
                let _error: Error = receive_requests(channel);
                // After a bad packet, the channel only comes back with the next computer.
                channel.shut_down();
            });
            *self.receiver.lock() = Some(expect_success(thread));
            self.observer.set_connected(Part::HostRequests, true);
        };
        let stop = || {
            if let Some(thread) = self.receiver.lock().take() {
                thread.join();
            }
            self.observer.set_connected(Part::HostRequests, false);
        };
        let manager = self.client.manager();
        let buffers = keep_connected(manager, SERVER_CHANNEL, buffers, &self.cancel, start, stop);
        *self.server_buffers.lock() = Some(buffers);
    }
}

/// Reads the requests of the computer until the connection ends.
///
/// The only one is `SetTargetName`. Like upstream, the console cannot change its name.
#[doc(alias = "HtcmiscRpcServer")]
fn receive_requests(channel: Channel<'_>) -> Error {
    loop {
        if let Err(error) = receive_request(channel) {
            return error;
        }
    }
}

fn receive_request(channel: Channel<'_>) -> Result {
    let mut header = Header::zeroed();
    receive_all(channel, bytemuck::bytes_of_mut(&mut header))?;
    let mut body = [0; SERVER_PACKET_SIZE - Header::SIZE];
    let size = usize::try_from(header.body_size).unwrap_or(0);
    receive_all(channel, body.get_mut(..size).ok_or(INVALID_SIZE)?)?;
    match header.category {
        Category::REQUEST => Ok(()),
        _ => Err(INVALID_CATEGORY),
    }
}

impl fmt::Debug for Misc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Misc")
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}
