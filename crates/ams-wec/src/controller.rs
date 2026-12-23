// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_reg::{FieldSet, Register, Registers};
use ams_tegra::pmc::{
    AUTO_WAKE_LVL_MASK, AUTO_WAKE2_LVL_MASK, BLINK_TIMER, CNTRL, CNTRL2, DPD_PADS_ORIDE, Pmc,
    WAKE_DEBOUNCE_EN, WAKE_LVL, WAKE_MASK, WAKE2_LVL, WAKE2_MASK,
};

use crate::{WakeEvent, WakeEventLevel};

/// The part of the power management controller that watches the wake events.
#[derive(Debug)]
pub struct WakeController<R> {
    registers: R,
}

impl<R: Registers<Pmc>> WakeController<R> {
    /// Sets up the controller. This does not change which events are enabled.
    #[doc(alias = "wec::Initialize")]
    pub fn new(registers: R) -> Self {
        const BLINK: bool = false;

        let this = Self { registers };
        this.write(WAKE_DEBOUNCE_EN, 0);
        this.write(BLINK_TIMER, 0x0800_8800);
        for (register, mask, is_set) in [
            (CNTRL, 0x800, true),
            (CNTRL, 0x400, false),
            (CNTRL, 0x200, true),
            (CNTRL, 0x100, false),
            (CNTRL, 0x40, false),
            (CNTRL, 0x20, false),
            (CNTRL2, 0x4000, true),
            (CNTRL2, 0x200, false),
            (CNTRL2, 0x1, true),
            (CNTRL, 0x80, BLINK),
            (DPD_PADS_ORIDE, 0x10_0000, BLINK),
        ] {
            this.update(register, mask, is_set);
        }
        this
    }

    /// Chooses the level of the pin that causes an event.
    #[doc(alias = "SetWakeEventLevel")]
    pub fn set_level(&self, event: WakeEvent, level: WakeEventLevel) {
        let (levels, auto_levels) = match event as u32 {
            0..32 => (WAKE_LVL, AUTO_WAKE_LVL_MASK),
            _ => (WAKE2_LVL, AUTO_WAKE2_LVL_MASK),
        };
        let (cleared, chosen) = match level {
            WakeEventLevel::Auto => (levels, auto_levels),
            WakeEventLevel::Low | WakeEventLevel::High => (auto_levels, levels),
        };
        self.update(cleared, bit(event), false);
        self.update(chosen, bit(event), level != WakeEventLevel::Low);
    }

    /// Chooses whether an event wakes the console.
    #[doc(alias = "SetWakeEventEnabled")]
    pub fn set_enabled(&self, event: WakeEvent, is_enabled: bool) {
        let mask = match event as u32 {
            0..32 => WAKE_MASK,
            _ => WAKE2_MASK,
        };
        self.update(mask, bit(event), is_enabled);
    }

    // Reading a register back makes sure that the write has arrived.

    fn write(&self, register: Register<Pmc>, value: u32) {
        self.registers.write(register, value);
        self.registers.read(register);
    }

    #[doc(alias = "UpdateControlBit")]
    fn update(&self, register: Register<Pmc>, mask: u32, is_set: bool) {
        let bits = if is_set { mask } else { 0 };
        self.registers.modify(register, FieldSet::new(mask, bits));
        self.registers.read(register);
    }
}

const fn bit(event: WakeEvent) -> u32 {
    1 << (event as u32 % u32::BITS)
}
