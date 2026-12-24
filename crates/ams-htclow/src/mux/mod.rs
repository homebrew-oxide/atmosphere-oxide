// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The channels that share a connection.

mod channel;
mod tasks;

use ams_results::Result;
use ams_results::htclow::{
    CHANNEL_ALREADY_EXIST, CHANNEL_BUFFER_OVERFLOW, CHANNEL_NOT_EXIST,
    INVALID_CHANNEL_STATE_DISCONNECTED, OUT_OF_CHANNEL, PROTOCOL_ERROR,
};
use ams_util::FixedMap;

use channel::Context;
pub(crate) use channel::{Channel, ChannelMemory, Memory};
pub(crate) use tasks::{MAX_TASKS, TaskId, Trigger};

use crate::control::StateMachine;
use crate::packet::{MAX_BODY_SIZE, PacketHeader, PacketType};
use crate::queue::Queue;
use crate::signals::Signals;
use crate::types::{ChannelKey, PROTOCOL_VERSION};
use tasks::Tasks;

/// How many channels can be open.
#[doc(alias = "MaxChannelCount")]
pub(crate) const MAX_CHANNELS: usize = 64;

/// How many channels that do not exist can wait for their error packet. A computer that sends to
/// more of them without reading does not get one for each.
const MAX_ERRORS: usize = 64;

#[derive(Debug)]
pub(crate) struct Mux {
    pub machine: StateMachine,
    /// Packets of the first channels in the order of the keys go first.
    channels: FixedMap<ChannelKey, Channel, MAX_CHANNELS>,
    tasks: Tasks,
    #[doc(alias = "GlobalSendBuffer")]
    errors: Queue<ChannelKey, MAX_ERRORS>,
    /// A bit for every slot that a channel has, or that still has the buffer of its caller.
    used_slots: u64,
    is_asleep: bool,
    version: i16,
}

const _: () = assert!(MAX_CHANNELS == u64::BITS as usize);

impl Mux {
    pub const fn new() -> Self {
        Self {
            machine: StateMachine::new(),
            channels: FixedMap::new(),
            tasks: Tasks::new(),
            errors: Queue::new(),
            used_slots: 0,
            is_asleep: false,
            version: PROTOCOL_VERSION,
        }
    }

    pub fn set_version(&mut self, version: i16) {
        self.version = version;
        for (_, channel) in self.channels.iter_mut() {
            channel.set_version(version);
        }
    }

    #[doc(alias = "CheckReceivedHeader")]
    pub fn check_header(&self, header: &PacketHeader) -> Result {
        let is_valid = match header.packet_type {
            PacketType::DATA => {
                header.version == self.version && header.body_size as usize <= MAX_BODY_SIZE
            }
            PacketType::MAX_DATA => header.version == self.version && header.body_size == 0,
            PacketType::ERROR => header.body_size == 0,
            _ => false,
        };
        if is_valid {
            Ok(())
        } else {
            Err(PROTOCOL_ERROR)
        }
    }

    /// Calls `f` with a channel and what it needs.
    fn with_channel<R>(
        &mut self,
        signals: &Signals,
        key: ChannelKey,
        f: impl FnOnce(&mut Channel, &mut Context<'_>) -> Result<R>,
    ) -> Result<R> {
        let channel = self.channels.get_mut(&key).ok_or(CHANNEL_NOT_EXIST)?;
        let mut cx = Context {
            machine: &mut self.machine,
            tasks: &mut self.tasks,
            signals,
        };
        f(channel, &mut cx)
    }

    /// Handles a packet and returns how much of the body the channel had room for. The rest has to
    /// come again later.
    #[doc(alias = "ProcessReceivePacket")]
    pub fn process_packet(
        &mut self,
        signals: &Signals,
        header: &PacketHeader,
        body: &[u8],
    ) -> Result<usize> {
        let result = self.with_channel(signals, header.channel, |channel, cx| {
            channel.process_packet(cx, header, body)
        });
        let tells_computer = match result {
            Err(CHANNEL_NOT_EXIST) => header.packet_type != PacketType::ERROR,
            Err(CHANNEL_BUFFER_OVERFLOW) => true,
            _ => false,
        };
        if tells_computer
            && !self.errors.iter().any(|key| *key == header.channel)
            && self.errors.push(header.channel)
        {
            signals.data.signal();
        }
        result
    }

    /// Returns the next packet to send and copies its data to the start of `body`. It stays in the
    /// queue until [`Self::remove_packet`].
    #[doc(alias = "QuerySendPacket")]
    pub fn next_packet(&mut self, signals: &Signals, body: &mut [u8]) -> Option<PacketHeader> {
        if let Some(channel) = self.errors.front() {
            return Some(PacketHeader::error(channel));
        }
        if self.is_asleep {
            return None;
        }
        self.channels
            .iter_mut()
            .find_map(|(_, channel)| channel.next_packet(signals, body))
    }

    pub fn remove_packet(&mut self, signals: &Signals, header: &PacketHeader) {
        if header.packet_type == PacketType::ERROR {
            self.errors.pop();
        } else {
            // The channel may be closed by now.
            let _ = self.with_channel(signals, header.channel, |channel, cx| {
                channel.remove_packet(cx, header);
                Ok(())
            });
        }
        self.tasks.notify_send_ready(signals);
    }

    /// Lets the channels follow the state of the connection.
    #[doc(alias = "UpdateChannelState")]
    pub fn update_channels(&mut self, signals: &Signals) {
        for (_, channel) in self.channels.iter_mut() {
            channel.update_state(&mut Context {
                machine: &mut self.machine,
                tasks: &mut self.tasks,
                signals,
            });
        }
    }

    /// Stops or starts sending when the connection falls asleep or wakes up.
    #[doc(alias = "UpdateMuxState")]
    pub fn update_sleep(&mut self, signals: &Signals) {
        self.is_asleep = self.machine.state().is_sleeping();
        if !self.is_asleep {
            signals.data.signal();
        }
    }

    /// Returns why `key` cannot be opened, or else a free slot for it.
    pub fn free_slot(&self, key: ChannelKey) -> Result<usize> {
        if self.channels.contains_key(&key) {
            return Err(CHANNEL_ALREADY_EXIST);
        }
        let slot = self.used_slots.trailing_ones() as usize;
        if slot < MAX_CHANNELS {
            Ok(slot)
        } else {
            Err(OUT_OF_CHANNEL)
        }
    }

    /// Opens a channel in a slot from [`Self::free_slot`].
    pub fn open(&mut self, signals: &Signals, mut channel: Channel) {
        let slot = channel.slot();
        self.used_slots |= 1 << slot;
        signals.channels[slot].clear();
        channel.set_version(self.version);
        channel.update_state(&mut Context {
            machine: &mut self.machine,
            tasks: &mut self.tasks,
            signals,
        });
        self.channels
            .insert(channel.key(), channel)
            .expect("the slot is free");
    }

    /// Closes a channel and returns it. Its slot stays in use until [`Self::free`].
    pub fn close(&mut self, signals: &Signals, key: ChannelKey) -> Option<Channel> {
        self.with_channel(signals, key, |channel, cx| {
            channel.abort(cx);
            Ok(())
        })
        .ok()?;
        self.channels.remove(&key)
    }

    pub const fn free(&mut self, slot: usize) {
        self.used_slots &= !(1 << slot);
    }

    pub fn channel(&self, key: ChannelKey) -> Result<&Channel> {
        self.channels.get(&key).ok_or(CHANNEL_NOT_EXIST)
    }

    pub fn begin_connect(&mut self, signals: &Signals, key: ChannelKey) -> Result<TaskId> {
        self.with_channel(signals, key, |channel, cx| channel.begin_connect(cx))
    }

    pub fn end_connect(&mut self, signals: &Signals, key: ChannelKey, task: TaskId) -> Result {
        self.end_task(task)?;
        self.with_channel(signals, key, |channel, cx| channel.end_connect(cx))
    }

    pub fn begin_flush(&mut self, signals: &Signals, key: ChannelKey) -> Result<TaskId> {
        self.with_channel(signals, key, |channel, cx| channel.begin_flush(cx))
    }

    pub fn begin_receive(
        &mut self,
        signals: &Signals,
        key: ChannelKey,
        size: usize,
    ) -> Result<TaskId> {
        self.with_channel(signals, key, |channel, cx| channel.begin_receive(cx, size))
    }

    pub fn end_receive(
        &mut self,
        signals: &Signals,
        key: ChannelKey,
        task: TaskId,
        out: &mut [u8],
    ) -> Result<usize> {
        // A channel that was disconnected still has what came before.
        self.tasks.finish(task);
        if out.is_empty() {
            return Ok(0);
        }
        self.with_channel(signals, key, |channel, cx| channel.end_receive(cx, out))
    }

    pub fn begin_send(
        &mut self,
        signals: &Signals,
        key: ChannelKey,
        data: &[u8],
    ) -> Result<(TaskId, usize)> {
        self.with_channel(signals, key, |channel, cx| channel.begin_send(cx, data))
    }

    /// Ends a task, and fails if that is because of the end of the channel.
    #[doc(alias = "FlushEnd")]
    #[doc(alias = "SendEnd")]
    #[doc(alias = "WaitReceiveEnd")]
    pub fn end_task(&mut self, task: TaskId) -> Result {
        match self.tasks.finish(task) {
            Some(Trigger::Disconnect) => Err(INVALID_CHANNEL_STATE_DISCONNECTED),
            _ => Ok(()),
        }
    }

    pub fn shut_down(&mut self, signals: &Signals, key: ChannelKey) -> Result {
        self.with_channel(signals, key, |channel, cx| channel.shut_down(cx))
    }
}
