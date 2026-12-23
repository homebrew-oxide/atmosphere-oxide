// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Secure platform services: keys, random numbers and facts about the console.
//!
//! - [`Spl`] is a session of one of the services, and [`KeySlot`] a place for a key.
//! - [`Random`] is a session of `csrng`.
//! - The traits with an `I` are the interfaces, for the server and for the services in between.
//! - [`smc`] calls the secure monitor without a service. Only few programs may do that.

#![no_std]
#![deny(unsafe_code)]

mod client;
mod interface;
#[allow(unsafe_code)]
pub mod smc;
mod types;

pub use ams_smc::{ConfigItem, HardwareState, HardwareType, RetailInteractiveDisplayState};
pub use client::{
    Crypto, CryptoService, Es, Fs, General, KeySlot, Manu, PreparedKeyService, Random, Service,
    Spl, Ssl,
};
pub use interface::*;
pub use types::{
    AES_BLOCK_SIZE, AES_KEY_SIZE, AccessKey, AesKey, BootReason, BootReasonValue, Cmac, IvCtr,
    KeySource, MemoryArrangement, SocType,
};
