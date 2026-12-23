// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The I2C buses of the console and the devices on them.
//!
//! [`driver`] uses the controllers directly and [`client`] uses the service that owns them. Both
//! have a type for an open device that implements [`Device`], so code for a device works with either
//! of them. [`server`] is the service.

#![no_std]
#![deny(unsafe_code)]

pub mod client;
mod command_list;
mod device_name;
pub mod driver;
mod interface;
pub mod server;
mod types;

pub use command_list::CommandList;
pub use device_name::{BusName, DeviceName, device_code, is_power_bus_device};
pub use interface::{IManager, ISession, ManagerClient, SessionClient};
pub use types::{Device, SpeedMode, TransactionOption};
