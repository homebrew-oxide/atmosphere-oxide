// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Access to devices through the kernel and the secure monitor, for system modules.
//!
//! [`map_registers`] is for registers that the kernel mapped into the process, and
//! [`call_registers`] for those that it can only reach through calls. A [`DeviceAddressSpace`]
//! decides which memory of the process a device can use.
//!
//! It is empty off the console.

#![no_std]
#![cfg(target_os = "horizon")]
#![deny(unsafe_code)]

#[allow(unsafe_code)]
mod address_space;
#[allow(unsafe_code)]
mod registers;

pub use address_space::DeviceAddressSpace;
pub use registers::{SystemCalls, call_registers, map_registers};
