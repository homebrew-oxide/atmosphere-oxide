// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// SHA-256 with the instructions of the processor where they exist.
#[cfg(target_os = "horizon")]
pub(crate) type Sha256 = ams_crypto_arm64::Sha256;

/// SHA-256 with the instructions of the processor where they exist.
#[cfg(not(target_os = "horizon"))]
pub(crate) type Sha256 = ams_crypto::Sha256;
