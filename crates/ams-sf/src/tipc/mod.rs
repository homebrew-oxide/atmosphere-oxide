// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The small protocol of the service manager.

mod call;
mod client;
mod server;

pub use call::Call;
pub use client::{TipcSession, send};
pub use server::{TipcFactory, TipcServer};

/// The tag of the request that closes a session.
const CLOSE_SESSION: u16 = 0xF;

/// The tag of the command with the ID zero.
const FIRST_COMMAND: u16 = 0x10;
