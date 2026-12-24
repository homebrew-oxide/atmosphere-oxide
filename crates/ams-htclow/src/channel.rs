// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_os::{Event, wait_any};
use ams_results::htclow::{
    CHANNEL_RECEIVE_BUFFER_EMPTY, CHANNEL_WAIT_CANCELLED, NON_BLOCKING_RECEIVE_FAILED,
};
use ams_results::{Error, Result};

use crate::manager::{Manager, State};
use crate::mux::{self, ChannelMemory, Memory};
use crate::packet::MAX_BODY_SIZE;
use crate::types::{ChannelConfig, ChannelKey, ChannelState, DriverType, ReceiveOption};

/// The memory of a channel. It is in use until [`Channel::close`].
#[derive(Debug)]
pub struct Buffers {
    pub receive: &'static mut [u8],
    pub send: &'static mut [u8],
}

/// Why [`Manager::open`] did not open a channel.
#[derive(Debug)]
pub struct OpenError {
    pub error: Error,
    pub buffers: Buffers,
}

impl From<OpenError> for Error {
    fn from(error: OpenError) -> Self {
        error.error
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

impl core::error::Error for OpenError {}

impl Manager {
    /// Opens a channel with its own buffers.
    ///
    /// # Errors
    ///
    /// - [`CHANNEL_ALREADY_EXIST`](ams_results::htclow::CHANNEL_ALREADY_EXIST) if it is open.
    /// - [`OUT_OF_CHANNEL`](ams_results::htclow::OUT_OF_CHANNEL) if 64 others are.
    pub fn open(
        &self,
        key: ChannelKey,
        config: ChannelConfig,
        buffers: Buffers,
    ) -> Result<Channel<'_>, OpenError> {
        let mut state = self.lock();
        let slot = match state.mux.free_slot(key) {
            Ok(slot) => slot,
            Err(error) => return Err(OpenError { error, buffers }),
        };
        let memory = ChannelMemory {
            receive: Memory::Owned(buffers.receive),
            send: Memory::Owned(buffers.send),
            has_data_to_send: false,
        };
        self.open_in_slot(&mut state, slot, key, config, memory);
        Ok(self.channel(key))
    }

    /// Opens a channel that writes what it receives to `memory`, and closes it after `f`.
    ///
    /// The data does not wait for a call of [`Channel::receive`]. Use [`Channel::wait_receive`] to
    /// find out how much of it is there.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::open`] and `f`.
    #[doc(alias = "SetReceiveBuffer")]
    pub fn with_receive_buffer<R>(
        &self,
        key: ChannelKey,
        config: ChannelConfig,
        memory: &mut [u8],
        f: impl FnOnce(Channel<'_>) -> Result<R>,
    ) -> Result<R> {
        let mut state = self.lock();
        let slot = state.mux.free_slot(key)?;
        let channel_memory = ChannelMemory {
            receive: Memory::Lent(memory.len()),
            ..Default::default()
        };
        let result = self.signals.loans[slot].lend(memory, || {
            self.open_in_slot(&mut state, slot, key, config, channel_memory);
            drop(state);
            let result = f(self.channel(key));
            self.lock().mux.close(&self.signals, key);
            result
        });
        self.lock().mux.free(slot);
        result
    }

    /// Opens a channel that sends `data` as soon as it is connected, and closes it after `f`.
    ///
    /// Use [`Channel::flush`] to wait until everything was sent.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::open`] and `f`.
    #[doc(alias = "SetSendBufferWithData")]
    pub fn with_data<R>(
        &self,
        key: ChannelKey,
        config: ChannelConfig,
        data: &[u8],
        f: impl FnOnce(Channel<'_>) -> Result<R>,
    ) -> Result<R> {
        let mut state = self.lock();
        let slot = state.mux.free_slot(key)?;
        let channel_memory = ChannelMemory {
            send: Memory::Lent(data.len()),
            has_data_to_send: true,
            ..Default::default()
        };
        let result = self.signals.loans[slot].lend_shared(data, || {
            self.open_in_slot(&mut state, slot, key, config, channel_memory);
            drop(state);
            let result = f(self.channel(key));
            self.lock().mux.close(&self.signals, key);
            result
        });
        self.lock().mux.free(slot);
        result
    }

    fn open_in_slot(
        &self,
        state: &mut State,
        slot: usize,
        key: ChannelKey,
        config: ChannelConfig,
        memory: ChannelMemory,
    ) {
        let max_body_size = match state.control.driver_type() {
            DriverType::Usb => MAX_BODY_SIZE,
            _ => ChannelConfig::DEFAULT.max_packet_size,
        };
        let channel = mux::Channel::new(key, slot, config, memory, max_body_size);
        state.mux.open(&self.signals, channel);
    }

    /// Returns a channel that is open. The methods of others fail with [`CHANNEL_NOT_EXIST`].
    ///
    /// [`CHANNEL_NOT_EXIST`]: ams_results::htclow::CHANNEL_NOT_EXIST
    pub const fn channel(&self, key: ChannelKey) -> Channel<'_> {
        Channel { manager: self, key }
    }
}

/// A stream of bytes in both directions between the console and a program on the computer.
///
/// Threads can share it.
#[doc(alias = "HtclowChannel")]
#[derive(Clone, Copy, Debug)]
pub struct Channel<'a> {
    manager: &'a Manager,
    key: ChannelKey,
}

impl<'a> Channel<'a> {
    pub const fn key(&self) -> ChannelKey {
        self.key
    }

    /// Ends the channel, and all waits for it on other threads. Returns the buffers from
    /// [`Manager::open`], or `None` if somebody else has closed it.
    pub fn close(self) -> Option<Buffers> {
        self.manager.update(|State { mux, .. }, signals| {
            let channel = mux.close(signals, self.key)?;
            let slot = channel.slot();
            match channel.into_memory() {
                (Memory::Owned(receive), Memory::Owned(send)) => {
                    mux.free(slot);
                    Some(Buffers { receive, send })
                }
                _ => None,
            }
        })
    }

    /// Returns the state. A closed channel is [`Disconnected`](ChannelState::Disconnected).
    #[doc(alias = "GetChannelState")]
    pub fn state(&self) -> ChannelState {
        self.manager
            .lock()
            .mux
            .channel(self.key)
            .map_or(ChannelState::Disconnected, mux::Channel::state)
    }

    /// Returns the event for changes of the state, which needs
    /// [`Event::clear`] before the state is read.
    ///
    /// # Errors
    ///
    /// [`CHANNEL_NOT_EXIST`] if the channel is closed.
    ///
    /// [`CHANNEL_NOT_EXIST`]: ams_results::htclow::CHANNEL_NOT_EXIST
    #[doc(alias = "GetChannelStateEvent")]
    pub fn state_event(&self) -> Result<&'a Event> {
        let manager = self.manager;
        let slot = manager.lock().mux.channel(self.key)?.slot();
        Ok(&manager.signals.channels[slot])
    }

    /// Waits until the computer is ready.
    ///
    /// # Errors
    ///
    /// - [`INVALID_CHANNEL_STATE`](ams_results::htclow::INVALID_CHANNEL_STATE) if the channel is
    ///   not [`Connectable`](ChannelState::Connectable).
    /// - [`INVALID_CHANNEL_STATE_DISCONNECTED`] if the computer goes away, or does not support the
    ///   channel.
    ///
    /// [`INVALID_CHANNEL_STATE_DISCONNECTED`]: ams_results::htclow::INVALID_CHANNEL_STATE_DISCONNECTED
    pub fn connect(&self) -> Result {
        let task = self
            .manager
            .update(|State { control, mux }, signals| -> Result<_> {
                let task = mux.begin_connect(signals, self.key)?;
                control.try_ready(mux, signals);
                Ok(task)
            })?;
        task.wait(&self.manager.signals);
        self.manager
            .update(|state, signals| state.mux.end_connect(signals, self.key, task))
    }

    /// Waits until everything was sent.
    ///
    /// # Errors
    ///
    /// [`INVALID_CHANNEL_STATE_DISCONNECTED`] if the connection ends before that.
    ///
    /// [`INVALID_CHANNEL_STATE_DISCONNECTED`]: ams_results::htclow::INVALID_CHANNEL_STATE_DISCONNECTED
    pub fn flush(&self) -> Result {
        let task = self
            .manager
            .update(|state, signals| state.mux.begin_flush(signals, self.key))?;
        task.wait(&self.manager.signals);
        self.manager.lock().mux.end_task(task)
    }

    /// Ends the connection of the channel. What was received before can still be read.
    #[doc(alias = "Shutdown")]
    pub fn shut_down(&self) {
        // It does not matter if there is no connection.
        let _ = self
            .manager
            .update(|state, signals| state.mux.shut_down(signals, self.key));
    }

    /// Receives data and returns how much.
    ///
    /// # Errors
    ///
    /// - [`NON_BLOCKING_RECEIVE_FAILED`] if there is nothing and it must not wait.
    /// - [`CHANNEL_RECEIVE_BUFFER_EMPTY`] if the connection ended and there is not enough.
    /// - [`CHANNEL_NOT_EXIST`] if the channel is closed.
    ///
    /// [`CHANNEL_NOT_EXIST`]: ams_results::htclow::CHANNEL_NOT_EXIST
    pub fn receive(&self, out: &mut [u8], option: ReceiveOption) -> Result<usize> {
        let (needed, first_wait) = match option {
            ReceiveOption::NonBlocking => (0, 0),
            ReceiveOption::Any => (1, 1),
            ReceiveOption::All => (out.len(), 1),
        };
        let mut received = 0;
        loop {
            let task = self
                .manager
                .update(|state, signals| state.mux.begin_receive(signals, self.key, first_wait))?;
            task.wait(&self.manager.signals);
            let result = self.manager.update(|state, signals| {
                let out = &mut out[received..];
                state.mux.end_receive(signals, self.key, task, out)
            });
            received += match result {
                Err(CHANNEL_RECEIVE_BUFFER_EMPTY) if option == ReceiveOption::NonBlocking => {
                    return Err(NON_BLOCKING_RECEIVE_FAILED);
                }
                result => result?,
            };
            if received >= needed.min(out.len()) {
                return Ok(received);
            }
        }
    }

    /// Sends data and returns how much. It is less than everything if the connection ends.
    ///
    /// This waits for room in the buffer, but not until the data was sent.
    ///
    /// # Errors
    ///
    /// Fails if the channel is not connected.
    pub fn send(&self, data: &[u8]) -> Result<usize> {
        let mut sent = 0;
        while sent < data.len() {
            let result = self
                .manager
                .update(|state, signals| state.mux.begin_send(signals, self.key, &data[sent..]));
            let (task, size) = match result {
                Ok(result) => result,
                Err(_) if sent > 0 => break,
                Err(error) => return Err(error),
            };
            sent += size;
            task.wait(&self.manager.signals);
            // If the connection has ended, the next round finds out.
            let _ = self.manager.lock().mux.end_task(task);
        }
        Ok(sent)
    }

    /// Waits until there are at least `size` bytes to receive.
    ///
    /// # Errors
    ///
    /// - [`CHANNEL_WAIT_CANCELLED`] if `cancel` is signaled.
    /// - [`INVALID_CHANNEL_STATE_DISCONNECTED`] if the connection ends before that.
    ///
    /// [`INVALID_CHANNEL_STATE_DISCONNECTED`]: ams_results::htclow::INVALID_CHANNEL_STATE_DISCONNECTED
    pub fn wait_receive(&self, size: usize, cancel: Option<&Event>) -> Result {
        let signals = &self.manager.signals;
        let task = self
            .manager
            .update(|state, signals| state.mux.begin_receive(signals, self.key, size))?;
        let is_cancelled = match cancel {
            Some(cancel) => {
                wait_any(&mut [cancel.into(), (&signals.tasks[task.index()]).into()]) == 0
            }
            None => {
                task.wait(signals);
                false
            }
        };
        let result = self.manager.lock().mux.end_task(task);
        if is_cancelled {
            return Err(CHANNEL_WAIT_CANCELLED);
        }
        result
    }
    /// Waits for data on two channels of the same [`Manager`]. Returns `true` if this one has at
    /// least `size` bytes, or else `false` if `other` has some, or its connection has ended.
    ///
    /// # Errors
    ///
    /// [`INVALID_CHANNEL_STATE_DISCONNECTED`] if the connection of this channel ends before that.
    ///
    /// [`INVALID_CHANNEL_STATE_DISCONNECTED`]: ams_results::htclow::INVALID_CHANNEL_STATE_DISCONNECTED
    pub fn wait_receive_or(&self, size: usize, other: &Channel<'_>) -> Result<bool> {
        let tasks = self.manager.update(|State { mux, .. }, signals| {
            let own = mux.begin_receive(signals, self.key, size)?;
            match mux.begin_receive(signals, other.key, 1) {
                Ok(other) => Ok([own, other]),
                Err(error) => {
                    let _ = mux.end_task(own);
                    Err(error)
                }
            }
        })?;
        let [own, other] = tasks
            .each_ref()
            .map(|task| &self.manager.signals.tasks[task.index()]);
        let is_own = wait_any(&mut [own.into(), other.into()]) == 0;
        let mut state = self.manager.lock();
        let [own, _] = tasks.map(|task| state.mux.end_task(task));
        match is_own {
            true => own.map(|()| true),
            false => Ok(false),
        }
    }
}
