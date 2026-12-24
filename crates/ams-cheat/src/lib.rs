// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Cheats: small programs that change the memory of the running application.
//!
//! [`CheatManager`] attaches to applications as a debugger, takes the cheats for them from the SD
//! card and runs them a few times per second. It also is the service `dmnt:cht`.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;

mod cheats;
mod continuer;
mod frozen;
mod machine;
mod manager;
mod service;

pub use machine::{
    Environment, MAX_PROGRAM_SIZE, Machine, READABLE_STATIC_REGISTERS, STATIC_REGISTERS,
};
pub use manager::{CheatManager, CheatMemory, Options};
