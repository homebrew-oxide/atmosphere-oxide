// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::LoanSlot;
use ams_results::Result;
use ams_results::htclow::{
    CHANNEL_BUFFER_HAS_NOT_ENOUGH_DATA, CHANNEL_BUFFER_OVERFLOW, CHANNEL_RECEIVE_BUFFER_EMPTY,
    CHANNEL_VERSION_NOT_MATCHED, INVALID_CHANNEL_STATE, INVALID_CHANNEL_STATE_DISCONNECTED,
    PROTOCOL_ERROR,
};

use super::tasks::{TaskId, TaskKind, Tasks, Trigger};
use crate::control::StateMachine;
use crate::packet::{HEADER_SIZE, PacketHeader, PacketType};
use crate::ring_buffer::RingBuffer;
use crate::signals::Signals;
use crate::types::{ChannelConfig, ChannelKey, ChannelState, PROTOCOL_VERSION};

/// The parts of the state that a channel changes besides itself.
pub(crate) struct Context<'a> {
    pub machine: &'a mut StateMachine,
    pub tasks: &'a mut Tasks,
    pub signals: &'a Signals,
}

/// Where the bytes of a ring buffer are.
#[derive(Debug, Default)]
pub(crate) enum Memory {
    #[default]
    None,
    Owned(&'static mut [u8]),
    /// In the loan slot of the channel.
    Lent(usize),
}

impl Memory {
    fn size(&self) -> usize {
        match self {
            Self::None => 0,
            Self::Owned(memory) => memory.len(),
            Self::Lent(size) => *size,
        }
    }

    fn read<R>(&self, loan: &LoanSlot, f: impl FnOnce(&[u8]) -> Result<R>) -> Result<R> {
        match self {
            Self::None => f(&[]),
            Self::Owned(memory) => f(memory),
            Self::Lent(_) => loan
                .read(f)
                .unwrap_or(Err(CHANNEL_BUFFER_HAS_NOT_ENOUGH_DATA)),
        }
    }

    fn write<R>(&mut self, loan: &LoanSlot, f: impl FnOnce(&mut [u8]) -> Result<R>) -> Result<R> {
        match self {
            Self::None => f(&mut []),
            Self::Owned(memory) => f(memory),
            Self::Lent(_) => loan.write(f).unwrap_or(Err(CHANNEL_BUFFER_OVERFLOW)),
        }
    }
}

/// The buffers of a new channel.
#[derive(Debug, Default)]
pub(crate) struct ChannelMemory {
    pub receive: Memory,
    pub send: Memory,
    /// Whether the send buffer is full of data.
    pub has_data_to_send: bool,
}

#[doc(alias = "ChannelImpl")]
#[derive(Debug)]
pub(crate) struct Channel {
    key: ChannelKey,
    /// The index of the event and the loan slot.
    slot: usize,
    version: i16,
    config: ChannelConfig,
    state: ChannelState,

    receive_buffer: RingBuffer,
    receive_memory: Memory,
    /// How much was received.
    offset: u64,
    /// The position up to which there is room for data.
    cur_max_data: u64,
    /// The last such position that the computer knows.
    prev_max_data: u64,
    /// A new such position that must be sent. Only the last one matters.
    pending_max_data: Option<u64>,

    send_buffer: RingBuffer,
    send_memory: Memory,
    max_body_size: usize,
    /// How much was put into the send buffer.
    total_send_size: u64,
    /// The position up to which the computer has room for data.
    share: Option<u64>,
}

impl Channel {
    pub fn new(
        key: ChannelKey,
        slot: usize,
        config: ChannelConfig,
        memory: ChannelMemory,
        max_body_size: usize,
    ) -> Self {
        let send_size = memory.send.size();
        let send_buffer = if memory.has_data_to_send {
            RingBuffer::full(send_size)
        } else {
            RingBuffer::new(send_size)
        };
        Self {
            key,
            slot,
            version: PROTOCOL_VERSION,
            config,
            state: ChannelState::Unconnectable,
            receive_buffer: RingBuffer::new(memory.receive.size()),
            receive_memory: memory.receive,
            offset: 0,
            cur_max_data: 0,
            prev_max_data: 0,
            pending_max_data: None,
            total_send_size: send_buffer.data_size() as u64,
            send_buffer,
            send_memory: memory.send,
            max_body_size: if config.flow_control {
                max_body_size.min(config.max_packet_size)
            } else {
                max_body_size
            },
            share: None,
        }
    }

    pub const fn key(&self) -> ChannelKey {
        self.key
    }

    pub const fn slot(&self) -> usize {
        self.slot
    }

    pub const fn state(&self) -> ChannelState {
        self.state
    }

    pub const fn set_version(&mut self, version: i16) {
        self.version = version;
    }

    /// Returns the buffers, first the one for receiving.
    pub fn into_memory(self) -> (Memory, Memory) {
        (self.receive_memory, self.send_memory)
    }

    fn check_state(&self, allowed: &[ChannelState]) -> Result {
        if allowed.contains(&self.state) {
            Ok(())
        } else if self.state == ChannelState::Disconnected {
            Err(INVALID_CHANNEL_STATE_DISCONNECTED)
        } else {
            Err(INVALID_CHANNEL_STATE)
        }
    }

    fn set_state(&mut self, cx: &mut Context<'_>, next: ChannelState) {
        debug_assert!(self.state.can_become(next));
        if self.state != next {
            self.state = next;
            cx.signals.channels[self.slot].signal();
        }
        if next == ChannelState::Disconnected {
            cx.signals.room.signal();
            cx.tasks.notify_disconnect(cx.signals, self.key);
        }
    }

    fn has_nothing_to_send(&self) -> bool {
        self.pending_max_data.is_none() && self.send_buffer.data_size() == 0
    }

    /// Ends the channel and drops what was not sent yet.
    #[doc(alias = "ShutdownForce")]
    pub fn abort(&mut self, cx: &mut Context<'_>) {
        self.pending_max_data = None;
        self.send_buffer = RingBuffer::default();
        self.set_state(cx, ChannelState::Disconnected);
    }

    /// Follows the state of the connection.
    pub fn update_state(&mut self, cx: &mut Context<'_>) {
        if cx.machine.must_shut_down(self.key) {
            self.abort(cx);
        }
        if cx.machine.state().is_readied() {
            cx.tasks.notify_connect_ready(cx.signals);
        }
        if cx.machine.is_connectable(self.key) {
            if self.state == ChannelState::Unconnectable {
                self.set_state(cx, ChannelState::Connectable);
            }
        } else if !cx.machine.state().is_connected() {
            match self.state {
                ChannelState::Connectable => {
                    self.set_state(cx, ChannelState::Unconnectable);
                    cx.machine.set_not_connecting(self.key);
                    // The connection that a thread waits for here would never count as one that is
                    // connecting again, so the thread has to start over.
                    cx.tasks.notify_disconnect(cx.signals, self.key);
                }
                ChannelState::Connected => self.abort(cx),
                ChannelState::Unconnectable | ChannelState::Disconnected => {}
            }
        }
    }

    /// Handles a packet and returns how much of the body there was room for.
    #[doc(alias = "ProcessReceivePacket")]
    pub fn process_packet(
        &mut self,
        cx: &mut Context<'_>,
        header: &PacketHeader,
        body: &[u8],
    ) -> Result<usize> {
        match header.packet_type {
            PacketType::DATA => self.process_data(cx, header, body),
            PacketType::MAX_DATA => {
                self.check_packet(header)?;
                self.update_share(cx, header.share)?;
                Ok(0)
            }
            PacketType::ERROR => {
                if matches!(
                    self.state,
                    ChannelState::Connected | ChannelState::Disconnected
                ) {
                    self.abort(cx);
                }
                Ok(0)
            }
            _ => Err(PROTOCOL_ERROR),
        }
    }

    fn check_packet(&self, header: &PacketHeader) -> Result {
        self.check_state(&[ChannelState::Connectable, ChannelState::Connected])?;
        if header.version != self.version {
            return Err(CHANNEL_VERSION_NOT_MATCHED);
        }
        Ok(())
    }

    fn update_share(&mut self, cx: &mut Context<'_>, share: u64) -> Result {
        if self.config.flow_control {
            if self.share.is_some_and(|current| share < current) {
                return Err(PROTOCOL_ERROR);
            }
            self.share = Some(share);
            cx.signals.data.signal();
        }
        Ok(())
    }

    fn process_data(
        &mut self,
        cx: &mut Context<'_>,
        header: &PacketHeader,
        body: &[u8],
    ) -> Result<usize> {
        self.check_packet(header)?;
        if header.offset != self.offset as u32 {
            return Err(PROTOCOL_ERROR);
        }
        self.update_share(cx, header.share)?;
        // Nobody makes room in a lent buffer.
        let can_wait = !self.config.flow_control && matches!(self.receive_memory, Memory::Owned(_));
        let body = match can_wait {
            true => &body[..body.len().min(self.receive_buffer.free_size())],
            false => body,
        };

        let Self {
            receive_buffer,
            receive_memory,
            ..
        } = self;
        let result = receive_memory.write(&cx.signals.loans[self.slot], |memory| {
            receive_buffer.write(memory, body)
        });
        if let Err(error) = result {
            // The computer ignores the flow control. A part of the stream is lost, so the channel
            // cannot go on.
            self.abort(cx);
            return Err(error);
        }
        self.offset += body.len() as u64;
        let data_size = self.receive_buffer.data_size();
        cx.tasks
            .notify_receive_data(cx.signals, self.key, data_size);
        Ok(body.len())
    }

    /// Returns the next packet and copies its data to the start of `body`. The packet stays in the
    /// channel until [`Self::remove_packet`].
    #[doc(alias = "QuerySendPacket")]
    #[doc(alias = "QueryNextPacket")]
    pub fn next_packet(&mut self, signals: &Signals, body: &mut [u8]) -> Option<PacketHeader> {
        if let Some(share) = self.pending_max_data {
            return Some(PacketHeader::max_data(self.key, self.version, share));
        }

        let data_size = self.send_buffer.data_size();
        let offset = self.total_send_size - data_size as u64;
        let sendable = if self.config.flow_control {
            let share = self.share?.saturating_sub(offset);
            data_size.min(usize::try_from(share).unwrap_or(usize::MAX))
        } else {
            data_size
        };
        let size = sendable.min(self.max_body_size).min(body.len());
        if size == 0 {
            return None;
        }

        let Self {
            send_buffer,
            send_memory,
            ..
        } = self;
        send_memory
            .read(&signals.loans[self.slot], |memory| {
                send_buffer.copy(memory, &mut body[..size])
            })
            .ok()?;
        self.prev_max_data = self.cur_max_data;
        Some(PacketHeader::data(
            self.key,
            self.version,
            size as u32,
            self.cur_max_data,
            offset as u32,
        ))
    }

    /// Removes a packet that was sent.
    pub fn remove_packet(&mut self, cx: &mut Context<'_>, header: &PacketHeader) {
        if header.packet_type == PacketType::MAX_DATA {
            if self.pending_max_data == Some(header.share) {
                self.pending_max_data = None;
            }
        } else {
            // The data can be gone, if the channel was aborted or is a new one.
            let _ = self.send_buffer.discard(header.body_size as usize);
        }
        if self.has_nothing_to_send() {
            cx.tasks.notify_send_buffer_empty(cx.signals, self.key);
        }
    }

    pub fn begin_connect(&mut self, cx: &mut Context<'_>) -> Result<TaskId> {
        self.check_state(&[ChannelState::Connectable])?;
        cx.machine.set_connecting(self.key);
        let task = cx.tasks.begin(cx.signals, self.key, TaskKind::Connect)?;
        if cx.machine.state().is_readied() {
            cx.tasks.complete(cx.signals, &task, Trigger::ConnectReady);
        }
        Ok(task)
    }

    pub fn end_connect(&mut self, cx: &mut Context<'_>) -> Result {
        self.check_state(&[ChannelState::Connectable])?;
        if self.config.handshake {
            self.cur_max_data = self.receive_buffer.size() as u64;
            self.announce_max_data(cx);
        } else {
            self.share = Some(self.config.initial_counter_max_data);
            if !self.has_nothing_to_send() {
                cx.signals.data.signal();
            }
        }
        self.set_state(cx, ChannelState::Connected);
        Ok(())
    }

    fn announce_max_data(&mut self, cx: &mut Context<'_>) {
        self.pending_max_data = Some(self.cur_max_data);
        self.prev_max_data = self.cur_max_data;
        cx.signals.data.signal();
    }

    pub fn begin_flush(&mut self, cx: &mut Context<'_>) -> Result<TaskId> {
        self.check_state(&[ChannelState::Connected])?;
        let task = cx.tasks.begin(cx.signals, self.key, TaskKind::Flush)?;
        if self.has_nothing_to_send() {
            cx.tasks
                .complete(cx.signals, &task, Trigger::SendBufferEmpty);
        }
        Ok(task)
    }

    pub fn begin_receive(&mut self, cx: &mut Context<'_>, size: usize) -> Result<TaskId> {
        self.check_state(&[ChannelState::Connected, ChannelState::Disconnected])?;
        let task = cx
            .tasks
            .begin(cx.signals, self.key, TaskKind::Receive(size))?;
        if self.receive_buffer.data_size() >= size {
            cx.tasks.complete(cx.signals, &task, Trigger::ReceiveData);
        } else if self.state == ChannelState::Disconnected {
            cx.tasks.complete(cx.signals, &task, Trigger::Disconnect);
        }
        Ok(task)
    }

    /// Takes what is there out of the receive buffer, which must not be empty.
    pub fn end_receive(&mut self, cx: &mut Context<'_>, out: &mut [u8]) -> Result<usize> {
        self.check_state(&[ChannelState::Connected, ChannelState::Disconnected])?;
        let size = out.len().min(self.receive_buffer.data_size());
        if size == 0 {
            return Err(CHANNEL_RECEIVE_BUFFER_EMPTY);
        }
        let Self {
            receive_buffer,
            receive_memory,
            ..
        } = self;
        receive_memory.read(&cx.signals.loans[self.slot], |memory| {
            receive_buffer.read(memory, &mut out[..size])
        })?;

        if self.config.flow_control {
            self.cur_max_data += size as u64;
            let known_room = self.prev_max_data.saturating_sub(self.offset);
            if known_room < (self.config.max_packet_size + HEADER_SIZE) as u64 {
                self.announce_max_data(cx);
            }
        } else {
            cx.signals.room.signal();
        }
        Ok(size)
    }

    /// Puts as much as fits into the send buffer, and returns how much that was. The task ends when
    /// it was everything, or else when something was sent.
    #[doc(alias = "DoSend")]
    pub fn begin_send(&mut self, cx: &mut Context<'_>, data: &[u8]) -> Result<(TaskId, usize)> {
        self.check_state(&[ChannelState::Connected])?;
        let task = cx.tasks.begin(cx.signals, self.key, TaskKind::Send)?;
        let size = data.len().min(self.send_buffer.free_size());
        let Self {
            send_buffer,
            send_memory,
            ..
        } = self;
        let result = send_memory.write(&cx.signals.loans[self.slot], |memory| {
            send_buffer.write(memory, &data[..size])
        });
        if let Err(error) = result {
            cx.tasks.finish(task);
            return Err(error);
        }
        self.total_send_size += size as u64;
        cx.signals.data.signal();
        if size == data.len() {
            cx.tasks.complete(cx.signals, &task, Trigger::SendComplete);
        }
        Ok((task, size))
    }

    pub fn shut_down(&mut self, cx: &mut Context<'_>) -> Result {
        self.check_state(&[ChannelState::Connected])?;
        self.set_state(cx, ChannelState::Disconnected);
        Ok(())
    }
}
