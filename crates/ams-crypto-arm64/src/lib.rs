// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! AES, SHA-1 and SHA-256 with the ARMv8 cryptography instructions.
//!
//! The types plug into the generic code of `ams-crypto`. The crate is empty
//! unless the target enables the instructions for all code, like the target of
//! the Switch does. That is what makes it safe to use them without a check.

#![no_std]
#![cfg(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "aes",
    target_feature = "sha2"
))]

mod aes;
mod sha1;
mod sha256;

pub use aes::{Aes, Aes128, Aes192, Aes256};

/// Selects the implementation with ARMv8 instructions.
#[derive(Clone, Copy, Debug)]
pub enum Armv8 {}

pub type Sha1 = ams_crypto::Sha1<Armv8>;
pub type Sha256 = ams_crypto::Sha256<Armv8>;
