// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Ciphers, hashes and RSA in safe Rust.
//!
//! Everything here is plain software, so it runs on every processor and on the
//! host. `ams-crypto-arm64` has versions of AES, SHA-1 and SHA-256 that use
//! the ARMv8 instructions and plug into the same generic code. Engines behind
//! other hardware can implement [`BlockCipher`] too.
//!
//! The software AES looks up its S-box in memory. Do not use it where an
//! attacker can observe the cache.
//!
//! Wrong buffer sizes are bugs of the caller and panic.

#![no_std]
#![forbid(unsafe_code)]

pub mod bignum;
mod bytes;
mod cipher;
mod drbg;
mod hash;
mod mac;
mod rsa;

pub use bytes::{ByteArray, clear, constant_time_eq};
pub use cipher::aes::{Aes, Aes128, Aes192, Aes256};
pub use cipher::cbc::{CbcDecryptor, CbcEncryptor};
pub use cipher::ccm::{CcmDecryptor, CcmEncryptor};
pub use cipher::ctr::Ctr;
pub use cipher::gcm::{Gcm, GcmDecryptor, GcmEncryptor};
pub use cipher::xts::{XtsDecryptor, XtsEncryptor};
pub use cipher::{BLOCK_SIZE, Block, BlockCipher, KeyInit};
pub use drbg::{CtrDrbg, DrbgError};
pub use hash::md5::Md5;
pub use hash::sha1::{Sha1, Sha1Engine};
pub use hash::sha3::{Sha3, Sha3_224, Sha3_256, Sha3_384, Sha3_512, Sha3Context, Sha3Size};
pub use hash::sha256::{Sha256, Sha256Context, Sha256Engine, sha256};
pub use hash::{Digest, Software};
pub use mac::cbc_mac::CbcMac;
pub use mac::cmac::Cmac;
pub use mac::hmac::Hmac;
pub use rsa::mgf::mgf1_xor;
pub use rsa::{RsaKey, RsaKeyError, oaep, pkcs1, pss};
