// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The server of the service `htc`, and what keeps the connection to the computer over sleep.
//!
//! - [`HtcManager`] is the object of the service.
//! - [`PowerStates`] tells the connection when the console goes to sleep and wakes up.

#![no_std]
#![forbid(unsafe_code)]

mod objects;
mod power;

pub use objects::{HtcManager, HtcServer, MAX_SESSIONS, SERVICE_NAME};
pub use power::{PowerStates, monitor_power_state};
