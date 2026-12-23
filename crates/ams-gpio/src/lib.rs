// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The general purpose pins of the console, which upstream calls pads.
//!
//! A [`DeviceCode`](ams_dd::DeviceCode) from [`device_code`] names a pad. [`driver`] reaches the pads
//! through the registers. Code that only needs open pads can take any [`Pad`].

#![no_std]
#![deny(unsafe_code)]

pub mod driver;
mod pad_name;
mod types;

pub use pad_name::{PadName, device_code};
pub use types::{Direction, InterruptMode, InterruptStatus, Pad, Value, WakePinDebugMode};
