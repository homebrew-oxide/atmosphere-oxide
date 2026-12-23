// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Channels between the console and a computer, over USB or the network.
//!
//! A [`Manager`] keeps the connection with the help of a [`Driver`]. Many channels share it, and
//! each one is a stream of bytes in both directions with its own flow control. A [`ChannelKey`]
//! names a channel. Four of them have a meaning for both sides, and the connection is only ready when
//! the console waits in [`Channel::connect`] for all of them.
//!
//! Everything that comes from the computer can be wrong. A bad header ends the connection. Other
//! packets that do not fit are dropped or end their channel. The memory for all of it is part of
//! the manager.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod channel;
mod control;
mod driver;
mod manager;
mod mux;
mod packet;
mod queue;
mod ring_buffer;
mod signals;
mod threads;
mod types;

pub use channel::{Buffers, Channel, OpenError};
pub use control::DeviceInfo;
pub use driver::{Driver, SOCKET_CONFIG, SOCKET_MEMORY_SIZE, SocketDriver, UsbDriver, UsbMemory};
pub use manager::{Manager, ManagerMemory};
pub use types::{
    ChannelConfig, ChannelKey, ChannelState, DriverType, ModuleId, PROTOCOL_VERSION, ReceiveOption,
};
