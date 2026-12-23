// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The mailbox at the start of the internal memory, which tells the secure
//! monitor and this program how far the other one is.

use ams_exo_boot::{BootloaderState, SecureMonitorState};
use ams_reg::{Block, Register, Registers};
use ams_util::Timer;

use crate::platform::{BOOT_LOADER_STATE, Devices, Mailbox, Platform, SECURE_MONITOR_STATE};

#[doc(alias = "InitializeSecureMonitorMailbox")]
pub fn clear<P: Platform>(devices: &Devices<P>) {
    for offset in (0..Mailbox::SIZE).step_by(4) {
        devices.mailbox.write(Register::new(offset), 0_u32);
    }
}

#[doc(alias = "SetBootloaderState")]
pub fn set_state<P: Platform>(devices: &Devices<P>, state: BootloaderState) {
    devices.mailbox.write(BOOT_LOADER_STATE, state.0);
    devices.cache.flush_all();
}

#[doc(alias = "WaitSecureMonitorState")]
pub fn wait_for<P: Platform>(devices: &Devices<P>, state: SecureMonitorState) {
    while devices.mailbox.read(SECURE_MONITOR_STATE) != state.0 {
        devices.cache.invalidate_all();
        devices.timer.wait_us(1);
    }
}
