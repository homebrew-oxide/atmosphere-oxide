// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_htclow::ChannelKey;
use ams_os::{ConditionVariable, Mutex, MutexGuard};
use ams_results::htc::{
    INVALID_CATEGORY, INVALID_SIZE, INVALID_TASK_ID, OUT_OF_RPC_TASK, TASK_NOT_COMPLETED,
};
use ams_results::{Error, Result, htc, htcs};
use ams_svc_user::{OwnedHandle, create_event, signal_event};

use super::packet::{Category, Header, Parameters};

/// How many tasks there can be, for all clients together.
#[doc(alias = "MaxRpcCount")]
pub const MAX_TASKS: usize = 0x48;

/// How many tasks can have a [`TaskEvent::Limited`].
#[doc(alias = "MaxEventCount")]
const MAX_LIMITED_EVENTS: usize = 0x22;

/// A task keeps this much of the bodies of its request and its answer.
pub const MAX_BODY_SIZE: usize = 0xE000;

/// The kernel event that tells another process about the end of a task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaskEvent {
    #[default]
    None,
    /// Only 34 tasks can have one of these.
    #[doc(alias = "HtcsSignalingTask")]
    Limited,
    Unlimited,
}

/// The sockets that a task is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sockets {
    #[default]
    None,
    One(i32),
    /// The body of the request is a list of them.
    InBody,
}

/// What a task asks the computer for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Request {
    pub protocol: i16,
    pub version: i16,
    #[doc(alias = "type")]
    pub kind: u16,
    pub body_size: usize,
    /// How long the body of the answer can be.
    pub max_response_size: usize,
    pub event: TaskEvent,
    pub sockets: Sockets,
    /// The task goes on when one of its sockets closes.
    pub outlives_sockets: bool,
    /// Tell the computer when a socket of the task closes.
    pub notifies_cancellation: bool,
}

/// The answer of the computer.
#[derive(Clone, Copy, Debug)]
pub struct Response<'a> {
    pub version: i16,
    pub params: Parameters,
    /// The numbers of the request.
    pub request_params: Parameters,
    /// The body of the request.
    pub request: &'a [u8],
    /// The body of the answer, or [`INVALID_SIZE`] if it was too long.
    pub body: Result<&'a [u8]>,
}

/// How far a task is.
#[doc(alias = "RpcTaskState")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    Started,
    /// The computer is ready for the data.
    Notified,
    Completed,
    /// The error says why.
    Cancelled(Error),
}

/// This has no payload, so that a free place is zero.
#[doc(alias = "RpcTaskCancelReason")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Free,
    Started,
    Notified,
    Completed,
    /// The computer still answers, which frees the task.
    #[doc(alias = "BySocket")]
    SocketClosed,
    #[doc(alias = "ClientFinalized")]
    Disconnected,
    #[doc(alias = "QueueNotAvailable")]
    NotConnected,
}

impl State {
    /// Returns the state as others see it.
    const fn public(self) -> Option<TaskState> {
        Some(match self {
            Self::Free => return None,
            Self::Started => TaskState::Started,
            Self::Notified => TaskState::Notified,
            Self::Completed => TaskState::Completed,
            Self::SocketClosed => TaskState::Cancelled(htc::TASK_CANCELLED),
            Self::Disconnected => TaskState::Cancelled(htc::CANCELLED),
            Self::NotConnected => TaskState::Cancelled(htc::TASK_QUEUE_NOT_AVAILABLE),
        })
    }
}

struct Slot {
    state: State,
    /// Counts the tasks in this place, so that nobody mixes up two of them.
    generation: u32,
    /// The channel of the client.
    owner: Option<ChannelKey>,
    /// The header of the request.
    header: Header,
    response_version: i16,
    response_params: Parameters,
    request_size: usize,
    response_size: usize,
    max_response_size: usize,
    sockets: Sockets,
    outlives_sockets: bool,
    notifies_cancellation: bool,
    event: TaskEvent,
    writable: Option<OwnedHandle>,
    readable: Option<OwnedHandle>,
    /// The bodies of the request and the response behind each other.
    body: [u8; MAX_BODY_SIZE],
}

impl Slot {
    const FREE: Self = Self {
        state: State::Free,
        generation: 0,
        owner: None,
        header: Header {
            protocol: 0,
            version: 0,
            category: Category::REQUEST,
            kind: 0,
            body_size: 0,
            task_id: 0,
            reserved: 0,
            params: [0; 5],
        },
        response_version: 0,
        response_params: [0; 5],
        request_size: 0,
        response_size: 0,
        max_response_size: 0,
        sockets: Sockets::None,
        outlives_sockets: false,
        notifies_cancellation: false,
        event: TaskEvent::None,
        writable: None,
        readable: None,
        body: [0; _],
    };

    fn response(&self) -> Response<'_> {
        let (request, rest) = self.body.split_at(self.request_size);
        Response {
            version: self.response_version,
            params: self.response_params,
            request_params: self.header.params,
            request,
            body: match self.response_size <= self.max_response_size {
                true => Ok(&rest[..self.response_size]),
                false => Err(INVALID_SIZE),
            },
        }
    }

    fn is_for(&self, socket: i32) -> bool {
        match self.sockets {
            Sockets::None => false,
            Sockets::One(own) => own == socket,
            Sockets::InBody => {
                let (sockets, _) = self.body[..self.request_size].as_chunks();
                sockets.iter().any(|own| i32::from_ne_bytes(*own) == socket)
            }
        }
    }

    fn set_state(&mut self, state: State) {
        self.state = state;
        if !matches!(state, State::Started | State::Notified)
            && let Some(event) = &self.writable
        {
            // The handle is valid as long as the task has it.
            let _ = signal_event(event.raw());
        }
    }
}

/// The places for tasks, in the order in which they are given out.
struct FreeList {
    /// So many have never been in use.
    used: usize,
    freed: [u8; MAX_TASKS],
    first: usize,
    count: usize,
}

impl FreeList {
    fn allocate(&mut self) -> Option<usize> {
        if self.used < MAX_TASKS {
            self.used += 1;
            return Some(self.used - 1);
        }
        if self.count == 0 {
            return None;
        }
        let index = self.freed[self.first];
        self.first = (self.first + 1) % MAX_TASKS;
        self.count -= 1;
        Some(index.into())
    }

    fn free(&mut self, index: usize) {
        self.freed[(self.first + self.count) % MAX_TASKS] = index as u8;
        self.count += 1;
    }
}

pub(super) struct Tasks {
    slots: [Slot; MAX_TASKS],
    free: FreeList,
    limited_events: usize,
}

/// Tells tasks apart that have the same ID one after the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ticket {
    pub id: u32,
    generation: u32,
}

impl Tasks {
    /// Creates a task. The first packet is in its place, but it is not on its way.
    pub fn begin(
        &mut self,
        owner: ChannelKey,
        request: &Request,
        write: impl FnOnce(u32, &mut [u8]) -> Result<Parameters>,
    ) -> Result<Ticket> {
        let index = self.free.allocate().ok_or(OUT_OF_RPC_TASK)?;
        let result = self.set_up(index, owner, request, write);
        if result.is_err() {
            self.remove(index);
        }
        result
    }

    fn set_up(
        &mut self,
        index: usize,
        owner: ChannelKey,
        request: &Request,
        write: impl FnOnce(u32, &mut [u8]) -> Result<Parameters>,
    ) -> Result<Ticket> {
        let slot = &mut self.slots[index];
        slot.owner = Some(owner);
        slot.state = State::Started;
        if request.event == TaskEvent::Limited {
            if self.limited_events >= MAX_LIMITED_EVENTS {
                return Err(htcs::INVALID_TASK);
            }
            self.limited_events += 1;
        }
        slot.event = request.event;
        if request.event != TaskEvent::None {
            let (writable, readable) = create_event()?;
            slot.writable = Some(writable);
            slot.readable = Some(readable);
        }
        if request.body_size.saturating_add(request.max_response_size) > MAX_BODY_SIZE {
            return Err(INVALID_SIZE);
        }
        let id = index as u32;
        let params = write(id, &mut slot.body[..request.body_size])?;
        slot.header = Header {
            protocol: request.protocol,
            version: request.version,
            category: Category::REQUEST,
            kind: request.kind,
            body_size: request.body_size as i64,
            task_id: id,
            reserved: 0,
            params,
        };
        slot.request_size = request.body_size;
        slot.response_size = 0;
        slot.max_response_size = request.max_response_size;
        slot.sockets = request.sockets;
        slot.outlives_sockets = request.outlives_sockets;
        slot.notifies_cancellation = request.notifies_cancellation;
        Ok(Ticket {
            id,
            generation: slot.generation,
        })
    }

    fn remove(&mut self, index: usize) {
        let slot = &mut self.slots[index];
        if slot.event == TaskEvent::Limited {
            self.limited_events -= 1;
        }
        slot.event = TaskEvent::None;
        slot.writable = None;
        slot.readable = None;
        slot.owner = None;
        slot.state = State::Free;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.free(index);
    }

    fn find(&self, owner: ChannelKey, id: u32) -> Result<usize> {
        let index = id as usize;
        match self.slots.get(index) {
            Some(slot) if slot.owner == Some(owner) => Ok(index),
            _ => Err(INVALID_TASK_ID),
        }
    }

    fn find_kind(&self, owner: ChannelKey, id: u32, kind: u16) -> Result<usize> {
        let index = self.find(owner, id)?;
        match self.slots[index].header.kind == kind {
            true => Ok(index),
            false => Err(INVALID_TASK_ID),
        }
    }

    pub fn ticket(&self, owner: ChannelKey, id: u32) -> Result<Ticket> {
        let generation = self.slots[self.find(owner, id)?].generation;
        Ok(Ticket { id, generation })
    }

    /// Returns the state of a task that is still the same one.
    pub fn state(&self, ticket: Ticket) -> Option<TaskState> {
        let slot = &self.slots[ticket.id as usize];
        if slot.generation != ticket.generation {
            return None;
        }
        slot.state.public()
    }

    pub fn cancel_without_queue(&mut self, ticket: Ticket) {
        self.slots[ticket.id as usize].set_state(State::NotConnected);
    }

    pub fn take_event(&mut self, owner: ChannelKey, id: u32) -> Result<OwnedHandle> {
        let index = self.find(owner, id)?;
        self.slots[index].readable.take().ok_or(INVALID_TASK_ID)
    }

    /// Writes a packet of a task and returns its size, unless the task is gone.
    pub fn write_packet(
        &self,
        ticket: Ticket,
        category: Category,
        out: &mut [u8],
    ) -> Option<usize> {
        self.state(ticket)?;
        let slot = &self.slots[ticket.id as usize];
        let mut header = Header {
            category,
            ..slot.header
        };
        let body = if category == Category::REQUEST {
            &slot.body[..slot.request_size]
        } else {
            header.body_size = 0;
            header.params = [0; 5];
            &[]
        };
        let (out_header, out_body) = out.split_at_mut(Header::SIZE);
        out_header.copy_from_slice(bytemuck::bytes_of(&header));
        out_body[..body.len()].copy_from_slice(body);
        Some(Header::SIZE + body.len())
    }

    /// Handles a packet of the computer.
    pub fn process(&mut self, owner: ChannelKey, header: &Header, body: &[u8]) -> Result {
        let index = self.find(owner, header.task_id)?;
        let slot = &mut self.slots[index];
        if let Some(TaskState::Cancelled(_)) = slot.state.public() {
            self.remove(index);
            return Ok(());
        }
        match header.category {
            Category::RESPONSE if slot.state != State::Completed => {
                slot.response_size = body.len();
                if body.len() <= slot.max_response_size {
                    slot.body[slot.request_size..][..body.len()].copy_from_slice(body);
                }
                slot.response_version = header.version;
                slot.response_params = header.params;
                slot.set_state(State::Completed);
                Ok(())
            }
            Category::RESPONSE => Err(INVALID_TASK_ID),
            Category::NOTIFICATION => {
                if slot.state == State::Started {
                    slot.set_state(State::Notified);
                }
                Ok(())
            }
            _ => Err(INVALID_CATEGORY),
        }
    }

    /// Lets `read` have the answer. The task stays.
    pub fn peek<R>(
        &self,
        owner: ChannelKey,
        id: u32,
        kind: u16,
        read: impl FnOnce(Response<'_>) -> R,
    ) -> Result<R> {
        let slot = &self.slots[self.find_kind(owner, id, kind)?];
        match slot.state {
            State::Completed => Ok(read(slot.response())),
            _ => Err(TASK_NOT_COMPLETED),
        }
    }

    pub fn end<R>(
        &mut self,
        owner: ChannelKey,
        id: u32,
        kind: u16,
        read: impl FnOnce(Response<'_>) -> Result<R>,
    ) -> Result<R> {
        let index = self.find_kind(owner, id, kind)?;
        let slot = &self.slots[index];
        let result = match (slot.state, slot.state.public()) {
            (State::Completed, _) => read(slot.response()),
            (State::SocketClosed, _) => return Err(htc::TASK_CANCELLED),
            (_, Some(TaskState::Cancelled(error))) => Err(error),
            _ => return Err(TASK_NOT_COMPLETED),
        };
        self.remove(index);
        result
    }

    /// Checks that a task belongs to a socket.
    pub fn check_socket(&self, owner: ChannelKey, id: u32, kind: u16, socket: i32) -> Result<bool> {
        let index = self.find_kind(owner, id, kind)?;
        Ok(self.slots[index].sockets == Sockets::One(socket))
    }

    /// Ends the tasks that wait for `socket`, and calls `notify` for those that the computer has to
    /// know of.
    pub fn cancel_socket(
        &mut self,
        owner: ChannelKey,
        socket: i32,
        mut notify: impl FnMut(Ticket),
    ) {
        for index in 0..MAX_TASKS {
            let slot = &mut self.slots[index];
            if slot.owner != Some(owner) || slot.outlives_sockets || !slot.is_for(socket) {
                continue;
            }
            match slot.state {
                // The computer does not answer these anymore, and neither does anybody else ask.
                State::Completed | State::Disconnected | State::NotConnected => self.remove(index),
                _ => {
                    if slot.notifies_cancellation {
                        notify(Ticket {
                            id: index as u32,
                            generation: slot.generation,
                        });
                    }
                    slot.set_state(State::SocketClosed);
                }
            }
        }
    }

    /// Ends all tasks of a client that lost its connection.
    pub fn cancel_all(&mut self, owner: ChannelKey) {
        for index in 0..MAX_TASKS {
            let slot = &mut self.slots[index];
            if slot.owner != Some(owner) {
                continue;
            }
            match slot.state {
                // There will be no answer to free it.
                State::SocketClosed => self.remove(index),
                _ => slot.set_state(State::Disconnected),
            }
        }
    }
}

/// The memory for the tasks of all clients. It has no other state, so all of it is zero at the start.
#[doc(alias = "RpcTaskTable")]
#[doc(alias = "RpcTaskIdFreeList")]
pub struct TaskTable {
    tasks: Mutex<Tasks>,
    /// Notified when the state of a task changes.
    pub(super) changed: ConditionVariable,
}

impl TaskTable {
    /// This is for a `static`. It is too large for a stack.
    #[expect(clippy::large_unopt_stack_frames, clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            tasks: Mutex::new(Tasks {
                slots: [Slot::FREE; MAX_TASKS],
                free: FreeList {
                    used: 0,
                    freed: [0; _],
                    first: 0,
                    count: 0,
                },
                limited_events: 0,
            }),
            changed: ConditionVariable::new(),
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Tasks> {
        self.tasks.lock()
    }
}

impl fmt::Debug for TaskTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskTable").finish_non_exhaustive()
    }
}
