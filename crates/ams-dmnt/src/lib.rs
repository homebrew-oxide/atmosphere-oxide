// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Cheats: small programs that change the memory of the running application.
//!
//! - [`CheatService`] is a session of `dmnt:cht`.
//! - [`ICheatInterface`] is the interface, for the server.

#![no_std]
#![forbid(unsafe_code)]

mod client;
mod interface;
mod types;

use ams_sm::ServiceName;

pub use client::CheatService;
pub use interface::*;
pub use types::{
    CheatDefinition, CheatEntry, CheatProcessMetadata, FrozenAddressEntry, FrozenAddressValue,
    MAX_OPCODES, MemoryRegionExtents,
};

pub const SERVICE_NAME: ServiceName = ServiceName::new("dmnt:cht");
