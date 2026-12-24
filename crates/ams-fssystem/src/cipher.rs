// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The AES that the storages use.

#[cfg(not(target_os = "horizon"))]
pub use ams_crypto::Aes128;
#[cfg(target_os = "horizon")]
pub use ams_crypto_arm64::Aes128;

pub const AES_BLOCK_SIZE: usize = ams_crypto::BLOCK_SIZE;

/// A key for AES with 128 bits.
pub type AesKey = [u8; 16];
