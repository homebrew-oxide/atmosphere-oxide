// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The four channels of the PWM controller.
//!
//! Upstream's names have a `PWM_CONTROLLER_` prefix.

use ams_reg::{Register, fields, registers};

use crate::Switch;

registers! {
    /// The four channels of the PWM controller.
    pub block Pwm: 0x40;

    PWM_CSR = 0x000;
}

fields! {
    Pwm:

    PWM_CSR_PFM = 0, 13;
    PWM_CSR_PWM = 16, 15;
    PWM_CSR_ENB: Switch = 31;
}

/// Returns the control register of a channel.
///
/// # Panics
///
/// Panics if there is no such channel.
#[doc(alias = "PWM_CONTROLLER_PWM_CHANNEL_OFFSET")]
pub const fn channel_csr(channel: usize) -> Register<Pwm> {
    assert!(channel < 4);
    PWM_CSR.add(0x10 * channel)
}
