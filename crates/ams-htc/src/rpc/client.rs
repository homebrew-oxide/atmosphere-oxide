// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_htclow::{Buffers, Channel, ChannelKey, Manager};
use ams_mem::StaticMemory;
use ams_os::thread::{JoinHandle, ThreadStorage, system};
use ams_os::{ConditionVariable, Event, Mutex, expect_success};
use ams_results::Result;
use ams_results::htc::{INVALID_SIZE, TASK_QUEUE_NOT_AVAILABLE};
use ams_svc_user::OwnedHandle;
use bytemuck::Zeroable;

use super::packet::{Category, Header, Parameters};
use super::tasks::{MAX_TASKS, Request, Response, TaskState, TaskTable, Ticket};
use crate::channel::{keep_connected, receive_all};

const STACK_SIZE: usize = 0x2000;

/// The size of the buffer of a channel, for each direction.
#[doc(alias = "DefaultBufferSize")]
const CHANNEL_BUFFER_SIZE: usize = 0x2_0000;

/// The size of the largest packet.
#[doc(alias = "BufferSize")]
const PACKET_SIZE: usize = 0xE400;

/// A task has a request, and it can tell the computer something twice: that it is ready for the
/// data, and that it was cancelled.
const QUEUE_SIZE: usize = 3 * MAX_TASKS;

/// The buffers and stacks of an [`RpcClient`]. It is separate, because all of it is zero at the
/// start.
pub struct RpcMemory {
    channel: StaticMemory<{ 2 * CHANNEL_BUFFER_SIZE }>,
    buffers: Mutex<Option<Buffers>>,
    received: Mutex<[u8; PACKET_SIZE]>,
    sent: Mutex<[u8; PACKET_SIZE]>,
    receive_thread: ThreadStorage<STACK_SIZE>,
    send_thread: ThreadStorage<STACK_SIZE>,
}

impl RpcMemory {
    /// This is for a `static`. It is too large for a stack.
    #[expect(clippy::large_unopt_stack_frames, clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            channel: StaticMemory::new(),
            buffers: Mutex::new(None),
            received: Mutex::new([0; _]),
            sent: Mutex::new([0; _]),
            receive_thread: ThreadStorage::new(),
            send_thread: ThreadStorage::new(),
        }
    }
}

impl fmt::Debug for RpcMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RpcMemory").finish_non_exhaustive()
    }
}

/// The packets that wait for the thread that sends them.
#[doc(alias = "RpcTaskQueue")]
struct Queue {
    /// There is a connection.
    is_open: bool,
    entries: [Option<(Ticket, Category)>; QUEUE_SIZE],
    first: usize,
    count: usize,
}

impl Queue {
    fn push(&mut self, ticket: Ticket, category: Category) -> Result {
        if !self.is_open || self.count == QUEUE_SIZE {
            return Err(TASK_QUEUE_NOT_AVAILABLE);
        }
        self.entries[(self.first + self.count) % QUEUE_SIZE] = Some((ticket, category));
        self.count += 1;
        Ok(())
    }

    fn pop(&mut self) -> Option<(Ticket, Category)> {
        let entry = self.entries[self.first].take()?;
        self.first = (self.first + 1) % QUEUE_SIZE;
        self.count -= 1;
        Some(entry)
    }
}

/// Sends requests of tasks over one channel and receives the answers.
///
/// Clients can share a [`TaskTable`]. Every task has the client that began it.
pub struct RpcClient {
    manager: &'static Manager,
    key: ChannelKey,
    tasks: &'static TaskTable,
    memory: &'static RpcMemory,
    queue: Mutex<Queue>,
    queue_changed: ConditionVariable,
    threads: Mutex<[Option<JoinHandle>; 2]>,
}

impl RpcClient {
    pub const fn new(
        manager: &'static Manager,
        key: ChannelKey,
        tasks: &'static TaskTable,
        memory: &'static RpcMemory,
    ) -> Self {
        Self {
            manager,
            key,
            tasks,
            memory,
            queue: Mutex::new(Queue {
                is_open: false,
                entries: [None; _],
                first: 0,
                count: 0,
            }),
            queue_changed: ConditionVariable::new(),
            threads: Mutex::new([const { None }; _]),
        }
    }

    pub const fn manager(&self) -> &'static Manager {
        self.manager
    }

    /// Connects to the computer again and again until `cancel` is signaled.
    ///
    /// `on_change` learns whether there is a connection. Without one, all tasks fail.
    pub fn run(&'static self, cancel: &Event, on_change: impl Fn(bool)) {
        let buffers = self.memory.buffers.lock().take().unwrap_or_else(|| {
            let (receive, send) = self.memory.channel.take().split_at_mut(CHANNEL_BUFFER_SIZE);
            Buffers { receive, send }
        });
        let start = |channel| {
            self.start(channel);
            on_change(true);
        };
        let stop = || {
            self.stop();
            on_change(false);
        };
        let buffers = keep_connected(self.manager, self.key, buffers, cancel, start, stop);
        *self.memory.buffers.lock() = Some(buffers);
    }

    fn start(&'static self, channel: Channel<'static>) {
        {
            let mut queue = self.queue.lock();
            queue.is_open = true;
            queue.entries = [None; _];
            queue.count = 0;
        }
        let RpcMemory {
            receive_thread,
            send_thread,
            ..
        } = self.memory;
        // A channel without one of the threads is of no use. The other one ends with it.
        let receive_options = system::HTC_HTCMISC_RECEIVE.options();
        let receive = receive_thread.spawn(&receive_options, move || {
            let _ = self.receive_packets(channel);
            channel.shut_down();
        });
        let send_options = system::HTC_HTCMISC_SEND.options();
        let send = send_thread.spawn(&send_options, move || {
            let _ = self.send_packets(channel);
            channel.shut_down();
        });
        *self.threads.lock() = [Some(expect_success(receive)), Some(expect_success(send))];
    }

    /// Ends the threads and all tasks. The channel is closed.
    #[doc(alias = "Cancel")]
    fn stop(&self) {
        self.queue.lock().is_open = false;
        self.queue_changed.notify_all();
        for thread in self.threads.lock().iter_mut() {
            if let Some(thread) = thread.take() {
                thread.join();
            }
        }
        self.tasks.lock().cancel_all(self.key);
        self.tasks.changed.notify_all();
    }

    #[doc(alias = "ReceiveThread")]
    fn receive_packets(&self, channel: Channel<'_>) -> Result {
        let mut buffer = self.memory.received.lock();
        loop {
            let mut header = Header::zeroed();
            receive_all(channel, bytemuck::bytes_of_mut(&mut header))?;
            // Upstream treats a negative size like zero.
            let body_size = usize::try_from(header.body_size).unwrap_or(0);
            if body_size > PACKET_SIZE - Header::SIZE {
                return Err(INVALID_SIZE);
            }
            let body = &mut buffer[..body_size];
            receive_all(channel, body)?;
            self.tasks.lock().process(self.key, &header, body)?;
            self.tasks.changed.notify_all();
        }
    }

    #[doc(alias = "SendThread")]
    fn send_packets(&self, channel: Channel<'_>) -> Result {
        let mut buffer = self.memory.sent.lock();
        while let Some((ticket, category)) = self.next_packet() {
            let packet = self
                .tasks
                .lock()
                .write_packet(ticket, category, &mut *buffer);
            // The task can be gone already.
            let Some(size) = packet else {
                continue;
            };
            if channel.send(&buffer[..size])? != size {
                return Err(INVALID_SIZE);
            }
        }
        Ok(())
    }

    /// Waits for the next packet to send. There is none after the end of the connection.
    #[doc(alias = "Take")]
    fn next_packet(&self) -> Option<(Ticket, Category)> {
        let mut queue = self.queue.lock();
        loop {
            if !queue.is_open {
                return None;
            }
            if let Some(entry) = queue.pop() {
                return Some(entry);
            }
            self.queue_changed.wait(&mut queue);
        }
    }

    fn push(&self, ticket: Ticket, category: Category) -> Result {
        self.queue.lock().push(ticket, category)?;
        self.queue_changed.notify_one();
        Ok(())
    }

    /// Begins a task and returns its ID.
    ///
    /// `write` gets the ID and the memory for the body of the request.
    ///
    /// # Errors
    ///
    /// - [`OUT_OF_RPC_TASK`](ams_results::htc::OUT_OF_RPC_TASK) if there are too many tasks.
    /// - [`INVALID_TASK`](ams_results::htcs::INVALID_TASK) if too many tasks have an event.
    ///
    /// It is no error if there is no connection, but the task fails.
    pub fn begin(
        &self,
        request: &Request,
        write: impl FnOnce(u32, &mut [u8]) -> Result<Parameters>,
    ) -> Result<u32> {
        let mut tasks = self.tasks.lock();
        let ticket = tasks.begin(self.key, request, write)?;
        if self.push(ticket, Category::REQUEST).is_err() {
            tasks.cancel_without_queue(ticket);
        }
        Ok(ticket.id)
    }

    /// Returns the event of a task for another process. This works once.
    #[doc(alias = "DetachReadableHandle")]
    pub fn take_event(&self, id: u32) -> Result<OwnedHandle> {
        self.tasks.lock().take_event(self.key, id)
    }

    /// Waits until a task is over. The result is `None` if somebody else has ended it.
    pub fn wait(&self, id: u32) -> Option<TaskState> {
        self.wait_while(id, |state| {
            matches!(state, TaskState::Started | TaskState::Notified)
        })
    }

    /// Waits until the computer is ready for the data of a task, or until the task is over.
    pub fn wait_notification(&self, id: u32) -> Option<TaskState> {
        self.wait_while(id, |state| state == TaskState::Started)
    }

    fn wait_while(&self, id: u32, condition: impl Fn(TaskState) -> bool) -> Option<TaskState> {
        let mut tasks = self.tasks.lock();
        let ticket = tasks.ticket(self.key, id).ok()?;
        loop {
            let state = tasks.state(ticket)?;
            if !condition(state) {
                return Some(state);
            }
            self.tasks.changed.wait(&mut tasks);
        }
    }

    /// Returns the state of a task.
    pub fn state(&self, id: u32) -> Option<TaskState> {
        self.wait_while(id, |_| false)
    }

    /// Tells the computer that the console is ready for the data of a task.
    pub fn notify(&self, id: u32) -> Result {
        let ticket = self.tasks.lock().ticket(self.key, id)?;
        self.push(ticket, Category::NOTIFICATION)
    }

    /// Reads the answer for a task and keeps the task.
    ///
    /// # Errors
    ///
    /// - [`INVALID_TASK_ID`](ams_results::htc::INVALID_TASK_ID) if there is no such task.
    /// - [`TASK_NOT_COMPLETED`](ams_results::htc::TASK_NOT_COMPLETED) if there is no answer.
    #[doc(alias = "GetResult")]
    pub fn peek<R>(&self, id: u32, kind: u16, read: impl FnOnce(Response<'_>) -> R) -> Result<R> {
        self.tasks.lock().peek(self.key, id, kind, read)
    }

    /// Reads the answer for a task and removes the task.
    ///
    /// # Errors
    ///
    /// - [`INVALID_TASK_ID`](ams_results::htc::INVALID_TASK_ID) if there is no such task.
    /// - [`TASK_NOT_COMPLETED`](ams_results::htc::TASK_NOT_COMPLETED) if there is no answer. The
    ///   task stays.
    /// - [`TASK_CANCELLED`](ams_results::htc::TASK_CANCELLED) if its socket was closed.
    /// - [`CANCELLED`](ams_results::htc::CANCELLED) if the connection has ended.
    /// - [`TASK_QUEUE_NOT_AVAILABLE`] if there was no connection.
    pub fn end<R>(
        &self,
        id: u32,
        kind: u16,
        read: impl FnOnce(Response<'_>) -> Result<R>,
    ) -> Result<R> {
        self.tasks.lock().end(self.key, id, kind, read)
    }

    /// Does a whole task.
    pub fn call<R>(
        &self,
        request: &Request,
        write: impl FnOnce(u32, &mut [u8]) -> Result<Parameters>,
        read: impl FnOnce(Response<'_>) -> Result<R>,
    ) -> Result<R> {
        let id = self.begin(request, write)?;
        self.wait(id);
        self.end(id, request.kind, read)
    }

    /// Returns whether a task belongs to a socket.
    ///
    /// # Errors
    ///
    /// [`INVALID_TASK_ID`](ams_results::htc::INVALID_TASK_ID) if there is no such task.
    #[doc(alias = "VerifyTaskIdWithHandle")]
    pub fn belongs_to(&self, id: u32, kind: u16, socket: i32) -> Result<bool> {
        self.tasks.lock().check_socket(self.key, id, kind, socket)
    }

    /// Ends all tasks that wait for a socket.
    #[doc(alias = "CancelBySocket")]
    pub fn cancel_socket(&self, socket: i32) {
        self.tasks.lock().cancel_socket(self.key, socket, |ticket| {
            // Without a connection the computer knows it anyway.
            let _ = self.push(ticket, Category::NOTIFICATION);
        });
        self.tasks.changed.notify_all();
    }
}

impl fmt::Debug for RpcClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RpcClient")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}
