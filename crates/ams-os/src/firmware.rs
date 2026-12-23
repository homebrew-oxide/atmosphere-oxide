// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The version of the system.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use ams_common::TargetFirmware;

static FIRMWARE: AtomicU32 = AtomicU32::new(TargetFirmware::CURRENT.raw());

/// Returns the version of the system that the program runs on.
///
/// This is the newest supported version until [`set_target_firmware`] is called.
#[doc(alias = "hos::GetVersion")]
pub fn target_firmware() -> TargetFirmware {
    TargetFirmware::from_raw(FIRMWARE.load(Relaxed))
}

/// Sets the version of the system. The startup code does this before anything depends on it.
pub fn set_target_firmware(version: TargetFirmware) {
    FIRMWARE.store(version.raw(), Relaxed);
}
