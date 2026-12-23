// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Pulse width modulation, which controls the fan and the backlight of the screen.
//!
//! [`driver`] uses the controller directly and [`client`] uses the service that owns it. Both have
//! a type for an open channel that implements [`Channel`]. [`server`] is the service.

#![no_std]
#![deny(unsafe_code)]

mod channel;
pub mod client;
pub mod driver;
mod interface;
pub mod server;

pub use channel::{Channel, ChannelName, device_code};
pub use interface::{ChannelSessionClient, IChannelSession, IManager, ManagerClient};
