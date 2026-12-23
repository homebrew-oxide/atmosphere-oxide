// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Driver for the security engine of the Tegra X1.
//!
//! The engine has slots for keys that software can use but not read. Mariko has
//! a second engine, which is only prepared and cleared here.
//!
//! All operations wait for the engine and panic if it reports an error, except
//! for those with `start` in their name.

#![no_std]
#![deny(unsafe_code)]

mod aes;
mod execute;
mod hash;
mod management;
mod oaep;
pub mod registers;
mod rng;
mod rsa;
mod suspend;

pub use aes::{AES_BLOCK_SIZE, AES_KEY_SLOT_COUNT, AesBlock, AesKeySlot, KeySize, Output};
pub use execute::DeviceList;
pub use hash::Sha256Hash;
pub use management::{KeySlotLock, SecurityEngine};
pub use rsa::{RSA_KEY_SLOT_COUNT, RSA_SIZE, RsaKeySlot};
pub use suspend::{Context, StickyBits};
