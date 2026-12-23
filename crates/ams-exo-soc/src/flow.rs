// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The flow controller, which stops and starts cores.

use ams_reg::{Register, Registers};
use ams_tegra::Switch;
use ams_tegra::flow_ctlr::{self as regs, CpunCsrEnableExt, FlowCtlr, HaltCpunEventsFlowMode};

const CPU_CSR: [Register<FlowCtlr>; 4] = [
    regs::CPU0_CSR,
    regs::CPU1_CSR,
    regs::CPU2_CSR,
    regs::CPU3_CSR,
];

const HALT_CPU_EVENTS: [Register<FlowCtlr>; 4] = [
    regs::HALT_CPU0_EVENTS,
    regs::HALT_CPU1_EVENTS,
    regs::HALT_CPU2_EVENTS,
    regs::HALT_CPU3_EVENTS,
];

const CC4_CORE_CTRL: [Register<FlowCtlr>; 4] = [
    regs::CC4_CORE0_CTRL,
    regs::CC4_CORE1_CTRL,
    regs::CC4_CORE2_CTRL,
    regs::CC4_CORE3_CTRL,
];

/// Methods with a `core` panic if there is no such core.
#[derive(Debug)]
pub struct FlowController<R> {
    registers: R,
}

impl<R: Registers<FlowCtlr>> FlowController<R> {
    pub const fn new(registers: R) -> Self {
        Self { registers }
    }

    pub const fn registers(&self) -> &R {
        &self.registers
    }

    #[doc(alias = "ResetCpuRegisters")]
    pub fn reset_core(&self, core: usize) {
        self.registers.write(CPU_CSR[core], 0);
        self.registers.write(HALT_CPU_EVENTS[core], 0);
    }

    /// Selects what loses power when the core waits for an interrupt.
    #[doc(alias = "SetCpuCsr")]
    pub fn set_power_gating(&self, core: usize, extent: CpunCsrEnableExt) {
        self.registers.write_fields(
            CPU_CSR[core],
            regs::CPUN_CSR_INTR_FLAG.value(true)
                | regs::CPUN_CSR_EVENT_FLAG.value(true)
                | regs::CPUN_CSR_ENABLE_EXT.value(extent)
                | regs::CPUN_CSR_WAIT_WFI_BITMAP.value(1 << core)
                | regs::CPUN_CSR_ENABLE.value(Switch::Enable),
        );
    }

    #[doc(alias = "SetHaltCpuEvents")]
    pub fn halt_core(&self, core: usize, resume_on_irq: bool) {
        let mut events = regs::HALT_CPUN_EVENTS_FLOW_MODE.value(HaltCpunEventsFlowMode::Waitevent);
        if resume_on_irq {
            events = events
                | regs::HALT_CPUN_EVENTS_LIC_IRQN.value(Switch::Enable)
                | regs::HALT_CPUN_EVENTS_LIC_FIQN.value(Switch::Enable)
                | regs::HALT_CPUN_EVENTS_GIC_IRQN.value(Switch::Enable)
                | regs::HALT_CPUN_EVENTS_GIC_FIQN.value(Switch::Enable);
        }
        self.registers.write_fields(HALT_CPU_EVENTS[core], events);
    }

    #[doc(alias = "SetCc4Ctrl")]
    pub fn set_cc4_control(&self, core: usize, value: u32) {
        self.registers.write(CC4_CORE_CTRL[core], value);
    }

    #[doc(alias = "ClearL2FlushControl")]
    pub fn clear_l2_flush_control(&self) {
        self.registers.write(regs::L2FLUSH_CONTROL, 0);
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Bus;

    use super::*;

    #[test]
    fn writes_the_registers_of_the_core() {
        let bus = Bus::new();
        let flow = FlowController::new(bus.block("flow"));
        flow.reset_core(1);
        flow.set_power_gating(2, CpunCsrEnableExt::PowergateCpuTurnoffCpurail);
        flow.halt_core(3, false);
        flow.halt_core(0, true);
        flow.set_cc4_control(3, 7);
        flow.clear_l2_flush_control();
        assert_eq!(
            bus.take_writes(),
            [
                ("flow", 0x018, 0),
                ("flow", 0x014, 0),
                ("flow", 0x020, 0xE401),
                ("flow", 0x024, 0x4000_0000),
                ("flow", 0x000, 0x4000_0F00),
                ("flow", 0x078, 7),
                ("flow", 0x094, 0)
            ]
        );
    }
}
