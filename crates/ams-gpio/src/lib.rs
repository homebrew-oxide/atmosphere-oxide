// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The general purpose pins of the console, which upstream calls pads.
//!
//! A [`DeviceCode`](ams_dd::DeviceCode) from [`device_code`] names a pad. [`driver`] reaches the pads
//! through the registers and [`client`] through the service that owns them. Both have a type for an
//! open pad that implements [`Pad`]. [`server`] is the service.

#![no_std]
#![deny(unsafe_code)]

pub mod client;
pub mod driver;
mod interface;
mod pad_name;
pub mod server;
mod types;

pub use interface::{IManager, IPadSession, ManagerClient, PadSessionClient};
pub use pad_name::{PadName, device_code};
pub use types::{Direction, InterruptMode, InterruptStatus, Pad, Value, WakePinDebugMode};
