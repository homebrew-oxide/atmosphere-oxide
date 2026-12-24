// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Calls to a development computer, its variables and the state of the connection.
//!
//! - [`rpc`] sends requests over a channel of [`ams_htclow`]. The services for sockets use it too.
//! - [`Misc`] reads variables of the computer and runs commands there.
//! - [`keep_connected`] waits for computers for a service with its own channel.
//! - [`Observer`] tells other programs whether there is a computer.

#![no_std]
#![forbid(unsafe_code)]

mod channel;
mod misc;
mod observer;
pub mod rpc;

pub use channel::keep_connected;
pub use misc::{Misc, MiscMemory};
pub use observer::{Observer, Part};
