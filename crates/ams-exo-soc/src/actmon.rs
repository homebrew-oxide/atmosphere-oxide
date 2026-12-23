// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The activity monitor, which can tell when the boot processor runs.

use ams_reg::{Registers, fields, registers, values};
use ams_tegra::Switch;

registers! {
    /// The activity monitor.
    pub block ActivityMonitor: 0x400;

    GLB_PERIOD_CTRL = 0x004;
    COP_CTRL = 0x0C0;
    COP_UPPER_WMARK = 0x0C4;
    COP_INTR_STATUS = 0x0E4;
}

fields! {
    ActivityMonitor:

    GLB_PERIOD_CTRL_SAMPLE_PERIOD = 0, 8;
    GLB_PERIOD_CTRL_SOURCE: PeriodSource = 8;

    COP_CTRL_K_VAL = 10, 3;
    COP_CTRL_ENB_PERIODIC: Switch = 18;
    COP_CTRL_AT_END_EN: Switch = 19;
    COP_CTRL_AVG_BELOW_WMARK_EN: Switch = 20;
    COP_CTRL_AVG_ABOVE_WMARK_EN: Switch = 21;
    COP_CTRL_WHEN_OVERFLOW_EN: Switch = 22;
    COP_CTRL_BELOW_WMARK_NUM = 23, 3;
    COP_CTRL_ABOVE_WMARK_NUM = 26, 3;
    COP_CTRL_CONSECUTIVE_BELOW_WMARK_EN: Switch = 29;
    COP_CTRL_CONSECUTIVE_ABOVE_WMARK_EN: Switch = 30;
    COP_CTRL_ENB: Switch = 31;
}

values! {
    pub enum PeriodSource { Msec, Usec }
}

/// Raises an interrupt when the boot processor wakes up.
#[derive(Debug)]
pub struct BpmpMonitor<R> {
    registers: R,
    is_active: bool,
}

impl<R: Registers<ActivityMonitor>> BpmpMonitor<R> {
    pub const fn new(registers: R) -> Self {
        Self {
            registers,
            is_active: false,
        }
    }

    #[doc(alias = "StartMonitoringBpmp")]
    pub fn start(&mut self) {
        self.registers.write_fields(
            GLB_PERIOD_CTRL,
            GLB_PERIOD_CTRL_SOURCE.value(PeriodSource::Usec)
                | GLB_PERIOD_CTRL_SAMPLE_PERIOD.value(0),
        );
        // The first event is enough for an interrupt.
        self.registers.write(COP_UPPER_WMARK, 0);
        self.is_active = true;
        self.registers.write_fields(
            COP_CTRL,
            COP_CTRL_ENB.value(Switch::Enable)
                | COP_CTRL_CONSECUTIVE_ABOVE_WMARK_EN.value(Switch::Enable)
                | COP_CTRL_ENB_PERIODIC.value(Switch::Enable),
        );
        // This makes sure that the write has arrived.
        self.registers.read(COP_CTRL);
    }

    #[doc(alias = "StopMonitoringBpmp")]
    pub fn stop(&mut self) {
        self.disable();
        self.is_active = false;
    }

    /// Acknowledges the interrupt and stops. Returns true if the monitor was
    /// started, which means that the caller has to act on the wake up.
    #[doc(alias = "HandleInterrupt")]
    pub fn handle_interrupt(&mut self) -> bool {
        self.disable();
        core::mem::take(&mut self.is_active)
    }

    fn disable(&self) {
        self.registers
            .write_fields(COP_CTRL, COP_CTRL_ENB.value(Switch::Disable));
        let status = self.registers.read(COP_INTR_STATUS);
        self.registers.write(COP_INTR_STATUS, status);
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Bus;

    use super::*;

    #[test]
    fn starts_and_handles_one_interrupt() {
        let bus = Bus::new();
        let registers = bus.block("actmon");
        let mut monitor = BpmpMonitor::new(registers.clone());

        monitor.start();
        assert_eq!(
            bus.take_writes(),
            [
                ("actmon", 0x004, 0x100),
                ("actmon", 0x0C4, 0),
                ("actmon", 0x0C0, 0xC004_0000)
            ]
        );

        registers.preset(COP_INTR_STATUS, 0x8000_0000);
        assert!(monitor.handle_interrupt());
        assert_eq!(
            bus.take_writes(),
            [("actmon", 0x0C0, 0), ("actmon", 0x0E4, 0x8000_0000)]
        );
        assert!(!monitor.handle_interrupt());
    }
}
