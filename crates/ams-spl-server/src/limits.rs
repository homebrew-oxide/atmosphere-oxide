// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How many sessions each service has.
//!
//! Some have more than in the official program, because modules of Atmosphère use them too.

#[doc(alias = "RandomMaxSessions")]
pub const RANDOM: usize = 10;
/// \[1.0.0-3.0.2\] `spl:`, when it still has the commands of all others.
#[doc(alias = "DeprecatedMaxSessions")]
pub const DEPRECATED: usize = 13;
#[doc(alias = "GeneralMaxSessions")]
pub const GENERAL: usize = 9;
#[doc(alias = "CryptoMaxSessions")]
pub const CRYPTO: usize = 7;
#[doc(alias = "SslMaxSessions")]
pub const SSL: usize = 2;
#[doc(alias = "EsMaxSessions")]
pub const ES: usize = 2;
#[doc(alias = "FsMaxSessions")]
pub const FS: usize = 3;
/// \[5.0.0+\]
#[doc(alias = "ManuMaxSessions")]
pub const MANU: usize = 1;

const WITH_KEYS: usize = CRYPTO + SSL + ES + FS + MANU;

const fn max(a: usize, b: usize) -> usize {
    if a > b { a } else { b }
}

/// The number of [`Service`](crate::Service) objects that can have key slots at the same time.
pub const OBJECTS: usize = max(DEPRECATED, WITH_KEYS);

/// The number of sessions of the whole program.
#[doc(alias = "NumSessions")]
pub const SESSIONS: usize = RANDOM + max(DEPRECATED, GENERAL + WITH_KEYS) + 1;

/// The size of the buffer that each session has for small data. Commands with keys and numbers
/// cannot get more than this.
#[doc(alias = "PointerBufferSize")]
pub const POINTER_BUFFER: usize = 0x800;
