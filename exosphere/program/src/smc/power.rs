// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Turning cores on and off.

use ams_reg::Registers;
use ams_tegra::flow_ctlr::CpunCsrEnableExt;
use ams_tegra::pmc::{self, PowerPartition};
use ams_tegra::{Power, Switch, clkrst};
use ams_util::Timer;

use super::{Arguments, CallError, ensure};
use crate::cpu::{CORE_COUNT, EntryContext};
use crate::platform::Platform;
use crate::{Exit, Monitor};

const PARTITIONS: [PowerPartition; CORE_COUNT] = [
    PowerPartition::Ce0,
    PowerPartition::Ce1,
    PowerPartition::Ce2,
    PowerPartition::Ce3,
];

impl<P: Platform> Monitor<P> {
    /// Remembers what this core loses without power.
    #[doc(alias = "SaveDebugRegisters")]
    #[doc(alias = "SetCoreOff")]
    #[doc(alias = "SetResetExpected")]
    pub(super) fn mark_core_off(&mut self) {
        let core = self.platform.current_core();
        let debug_registers = self.platform.lock_debug_registers();
        let context = &mut self.cores[core];
        context.debug_registers = Some(debug_registers);
        context.is_on = false;
        context.is_reset_expected = true;
    }

    /// Prepares this core for losing its power as soon as it waits for an
    /// interrupt.
    #[doc(alias = "SmcPowerOffCpu")]
    #[doc(alias = "PowerOffCpuImpl")]
    pub(crate) fn power_off_core(&mut self) -> Exit {
        let core = self.platform.current_core();
        let flow = &self.devices.flow;
        flow.set_power_gating(core, CpunCsrEnableExt::PowergateCpuOnly);
        flow.halt_core(core, false);
        flow.set_cc4_control(core, 0);
        self.mark_core_off();
        Exit::PowerOffCore
    }

    pub(super) fn power_on_core(&mut self, arguments: &Arguments) -> Result<(), CallError> {
        let [_, core, address, argument, ..] = arguments.0;
        let core = core as u32 as usize;
        ensure(core < CORE_COUNT, CallError::PsciInvalidParameters)?;
        ensure(!self.cores[core].is_on, CallError::PsciAlreadyOn)?;
        self.set_entry_context(core, EntryContext { argument, address });

        let clocks = self.devices.clocks.registers();
        let resets = 1u32 << core | 1 << (core + 16);
        clocks.write(clkrst::RST_CPUG_CMPLX_SET, resets);
        self.power_on_partition(PARTITIONS[core]);
        clocks.write(clkrst::RST_CPUG_CMPLX_CLR, resets);
        Ok(())
    }

    /// Like Nintendo, this goes on if the hardware needs too long.
    fn power_on_partition(&self, partition: PowerPartition) {
        let registers = self.devices.power.registers();
        let is_on = || registers.has(pmc::PWRGATE_STATUS, partition.status().value(Power::On));
        let is_idle = || {
            let start = pmc::PWRGATE_TOGGLE_START.value(Switch::Disable);
            registers.has(pmc::PWRGATE_TOGGLE, start)
        };
        if is_on() || !self.wait_until(is_idle) {
            return;
        }
        registers.write_fields(
            pmc::PWRGATE_TOGGLE,
            pmc::PWRGATE_TOGGLE_START.value(Switch::Enable)
                | pmc::PWRGATE_TOGGLE_PARTID.value(partition as u32),
        );
        self.wait_until(is_on);
    }

    /// Returns false if the condition is not true after five milliseconds.
    fn wait_until(&self, condition: impl Fn() -> bool) -> bool {
        (0..=5000).any(|_| {
            let is_true = condition();
            if !is_true {
                self.devices.timer.wait_us(1);
            }
            is_true
        })
    }
}

#[cfg(test)]
mod tests {
    use ams_tegra::flow_ctlr;

    use super::*;
    use crate::cpu::DebugRegisters;
    use crate::testing::{Setup, saved_events};

    fn power_on(setup: &mut Setup, core: u64) -> u64 {
        let mut arguments = Arguments([0xC400_0003, core, 0x8006_0000, 0x55, 0, 0, 0, 0]);
        assert_eq!(setup.monitor.handle_call(1, &mut arguments), None);
        arguments.0[0]
    }

    #[test]
    fn turns_a_core_on() {
        let mut setup = Setup::erista();
        setup.pmc.preset(pmc::PWRGATE_STATUS, 1 << 14);
        let status = setup.pmc.clone();
        setup.pmc.on_write(pmc::PWRGATE_TOGGLE, move |value| {
            status.preset(pmc::PWRGATE_STATUS, 1 << 14 | 1 << (value & 0x1F));
            value & !(1 << 8)
        });
        saved_events(&setup.bus);
        assert_eq!(power_on(&mut setup, 2), 0);
        let expected = [
            ("clkrst", 0x450, 0x4_0004),
            ("pmc", 0x30, 0x10A),
            ("clkrst", 0x454, 0x4_0004),
        ];
        assert_eq!(saved_events(&setup.bus), expected);

        setup.monitor.platform.core = 2;
        let entry = setup.monitor.take_entry_context();
        assert_eq!((entry.address, entry.argument), (0x8006_0000, 0x55));
        setup.monitor.platform.core = 0;
        assert_eq!(power_on(&mut setup, 2), 0xFFFF_FFFC);
    }

    #[test]
    fn starts_a_core_even_if_its_power_is_late() {
        let mut setup = Setup::erista();
        saved_events(&setup.bus);
        assert_eq!(power_on(&mut setup, 1), 0);
        let writes = saved_events(&setup.bus);
        assert_eq!(writes.last(), Some(&("clkrst", 0x454, 0x2_0002)));
    }

    #[test]
    fn there_are_four_cores() {
        let mut setup = Setup::erista();
        assert_eq!(power_on(&mut setup, 4), 0xFFFF_FFFE);
        assert_eq!(power_on(&mut setup, u64::MAX), 0xFFFF_FFFE);
    }

    #[test]
    fn turns_itself_off() {
        let mut setup = Setup::erista();
        setup.monitor.platform.core = 1;
        setup.monitor.cores[1].is_on = true;
        setup.monitor.platform.debug_registers.mdscr_el1 = 7;
        let mut arguments = Arguments([0x8400_0002, 0, 0, 0, 0, 0, 0, 0]);
        let exit = setup.monitor.handle_call(1, &mut arguments);
        assert_eq!(exit, Some(Exit::PowerOffCore));
        assert_eq!(setup.flow.peek(flow_ctlr::CPU1_CSR), 0xC201);
        assert_eq!(setup.flow.peek(flow_ctlr::HALT_CPU1_EVENTS), 2 << 29);
        let context = &setup.monitor.cores[1];
        assert!(!context.is_on && context.is_reset_expected);
        let debug_registers = DebugRegisters {
            mdscr_el1: 7,
            ..Default::default()
        };
        assert_eq!(context.debug_registers, Some(debug_registers));
    }
}
