// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::{AtomicU32, Ordering};

use ams_fs::SpeedEmulationMode;

static MODE: AtomicU32 = AtomicU32::new(SpeedEmulationMode::NONE.0);

/// Sets whether storages pretend to be faster or slower than they are.
#[doc(alias = "SpeedEmulationConfiguration")]
pub fn set_speed_emulation_mode(mode: SpeedEmulationMode) {
    MODE.store(mode.0, Ordering::SeqCst);
}

#[doc(alias = "GetSpeedEmulationMode")]
pub fn speed_emulation_mode() -> SpeedEmulationMode {
    SpeedEmulationMode(MODE.load(Ordering::SeqCst))
}
