// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The way to turn the main processor on.

use core::hint::black_box;

use ams_exo_soc::pmic::Pmic;
use ams_reg::Registers;
use ams_tegra::clkrst::{
    self, BurstState, CclkDividerIrq, CclkSource, ClkSourceMselectClkSrc, Device, I2cClockSource,
};
use ams_tegra::flow_ctlr::{self, BpmpClusterControlActiveCluster, RamRepairSts};
use ams_tegra::gpio::Port;
use ams_tegra::pinmux::{self, AuxDvfsPwmPm, AuxTristate};
use ams_tegra::pmc::{self, PowerPartition};
use ams_tegra::{Power, Switch, mselect, sb};
use ams_util::Timer;

use crate::{Devices, Platform, wait_for, wait_while};

impl<P: Platform> Devices<'_, P> {
    #[doc(alias = "InitializeCpuCluster")]
    pub(crate) fn initialize_cluster(&self) {
        let clocks = self.clocks.registers();
        let power = self.power.registers();

        self.start_reset(Device::CSITE);
        clocks.modify(
            clkrst::CPU_SOFTRST_CTRL2,
            clkrst::CPU_SOFTRST_CTRL2_CAR2PMC_CPU_ACK_WIDTH.value(0),
        );
        // The monitor has stored where its first core starts.
        let entry = power.read(pmc::SECURE_SCRATCH34);
        self.system.write(sb::AA64_RESET_LOW, entry | 1);
        let entry = power.read(pmc::SECURE_SCRATCH35);
        self.system.write(sb::AA64_RESET_HIGH, entry);

        for divider in [clkrst::SUPER_CCLKG_DIVIDER, clkrst::SUPER_CCLKLP_DIVIDER] {
            let no_impact = CclkDividerIrq::NoImpact;
            clocks.write_fields(
                divider,
                clkrst::SUPER_CCLK_DIVIDER_SUPER_CDIV_ENB.value(Switch::Enable)
                    | clkrst::SUPER_CCLK_DIVIDER_SUPER_CDIV_DIS_FROM_COP_FIQ.value(no_impact)
                    | clkrst::SUPER_CCLK_DIVIDER_SUPER_CDIV_DIS_FROM_CPU_FIQ.value(no_impact)
                    | clkrst::SUPER_CCLK_DIVIDER_SUPER_CDIV_DIS_FROM_COP_IRQ.value(no_impact)
                    | clkrst::SUPER_CCLK_DIVIDER_SUPER_CDIV_DIS_FROM_CPU_IRQ.value(no_impact)
                    | clkrst::SUPER_CCLK_DIVIDER_SUPER_CDIV_DIVIDEND.value(0)
                    | clkrst::SUPER_CCLK_DIVIDER_SUPER_CDIV_DIVISOR.value(0),
            );
        }
        self.start_clock(Device::CSITE);
        self.end_reset(Device::CSITE);

        self.start_mselect();

        clocks.modify(
            clkrst::PLLX_BASE,
            clkrst::PLLX_BASE_PLLX_ENABLE.value(Switch::Disable),
        );
        power.clear_bits(pmc::SCRATCH190, 1);
        power.write(pmc::DPD_SAMPLE, 0);
        self.timer.wait_us(10);

        self.start_power_supply();
        self.repair_ram();
        self.enable_partition(PowerPartition::C0nc);
        self.start_cluster_clocks();
        clocks.write_fields(
            clkrst::RST_CPUG_CMPLX_CLR,
            clkrst::RST_CPUG_CMPLX_CLR_CLR_NONCPURESET.value(Switch::Enable),
        );
    }

    /// Starts the bridge between the cluster and the buses.
    fn start_mselect(&self) {
        self.clocks.registers().write_fields(
            clkrst::CLK_SOURCE_MSELECT,
            clkrst::CLK_SOURCE_MSELECT_MSELECT_CLK_SRC.value(ClkSourceMselectClkSrc::PllpOut0)
                // This divides by four.
                | clkrst::CLK_SOURCE_MSELECT_MSELECT_CLK_DIVISOR.value(6),
        );
        self.start_clock(Device::MSELECT);
        self.timer.wait_us(2);
        self.end_reset(Device::MSELECT);

        // Its error responses do not work.
        self.mselect.modify(
            mselect::CONFIG,
            mselect::CONFIG_ERR_RESP_EN_SLAVE1.value(Switch::Disable)
                | mselect::CONFIG_ERR_RESP_EN_SLAVE2.value(Switch::Disable)
                | mselect::CONFIG_WRAP_TO_INCR_SLAVE0.value(Switch::Enable)
                | mselect::CONFIG_WRAP_TO_INCR_SLAVE1.value(Switch::Enable)
                | mselect::CONFIG_WRAP_TO_INCR_SLAVE2.value(Switch::Enable),
        );
    }

    /// Turns the regulator for the cores on.
    fn start_power_supply(&self) {
        let clocks = self.clocks.registers();
        let power = self.power.registers();

        // RTS of UART B is pin 2 of its port. It must be low.
        const PIN: u32 = 1 << 2;
        self.gpio.set_bits(Port::G.config(), PIN);
        self.gpio.set_bits(Port::G.output_enable(), PIN);
        self.gpio.clear_bits(Port::G.output(), PIN);

        self.pinmux.write_fields(
            pinmux::AUX_DVFS_PWM,
            pinmux::AUX_TRISTATE.value(AuxTristate::Tristate)
                | pinmux::AUX_DVFS_PWM_PM.value(AuxDvfsPwmPm::Cldvfs),
        );
        self.pinmux.read(pinmux::AUX_DVFS_PWM);
        for pin in [pinmux::AUX_PWR_I2C_SCL, pinmux::AUX_PWR_I2C_SDA] {
            self.pinmux
                .write_fields(pin, pinmux::AUX_E_INPUT.value(Switch::Enable));
        }

        self.start_clock(Device::DVFS);
        clocks.write_fields(
            clkrst::CLK_SOURCE_DVFS_REF,
            clkrst::CLK_SOURCE_DVFS_REF_DVFS_REF_CLK_SRC.value(I2cClockSource::PllpOut0)
                | clkrst::CLK_SOURCE_DVFS_REF_DVFS_REF_DIVISOR.value(14),
        );
        clocks.write_fields(
            clkrst::CLK_SOURCE_DVFS_SOC,
            clkrst::CLK_SOURCE_DVFS_SOC_DVFS_SOC_CLK_SRC.value(I2cClockSource::PllpOut0)
                | clkrst::CLK_SOURCE_DVFS_SOC_DVFS_SOC_DIVISOR.value(14),
        );

        self.start_clock(Device::I2C5);
        self.start_reset(Device::I2C5);
        self.timer.wait_us(5);
        clocks.write_fields(
            clkrst::CLK_SOURCE_I2C5,
            clkrst::CLK_SOURCE_I2C5_I2C5_CLK_SRC.value(I2cClockSource::PllpOut0)
                | clkrst::CLK_SOURCE_I2C5_I2C5_CLK_DIVISOR.value(4),
        );
        self.end_reset(Device::I2C5);
        Pmic::new(&self.i2c5).set_enable_bit(self.fuses.regulator());
        self.timer.wait_us(2_000);

        self.enable_partition(PowerPartition::Crail);
        power.write(pmc::SET_SW_CLAMP, 0);
        power.write_fields(
            pmc::REMOVE_CLAMPING_CMD,
            pmc::REMOVE_CLAMPING_COMMAND_CRAIL.value(Switch::Enable),
        );
        let clamp = pmc::CLAMP_STATUS_CRAIL.value(Switch::Enable);
        wait_while(power, pmc::CLAMP_STATUS, clamp);
        spin(8);

        self.start_reset(Device::I2C5);
        self.stop_clock(Device::I2C5);
        self.stop_clock(Device::DVFS);
    }

    /// Lets the caches of the fast cluster replace their broken cells.
    fn repair_ram(&self) {
        let slow_cluster = flow_ctlr::BPMP_CLUSTER_CONTROL_ACTIVE_CLUSTER
            .value(BpmpClusterControlActiveCluster::Slow);
        if !self.flow.has(flow_ctlr::BPMP_CLUSTER_CONTROL, slow_cluster) {
            self.flow.write_fields(
                flow_ctlr::RAM_REPAIR,
                flow_ctlr::RAM_REPAIR_REQ.value(Switch::Enable),
            );
            let done = flow_ctlr::RAM_REPAIR_STS.value(RamRepairSts::Done);
            wait_for(&self.flow, flow_ctlr::RAM_REPAIR, done);
        }
    }

    fn start_cluster_clocks(&self) {
        self.start_clock(Device::PLLP_OUT_CPU);
        self.timer.wait_us(2);
        self.start_clock(Device::CPU);
        self.start_clock(Device::CPUG);
        self.timer.wait_us(10);
        for policy in [clkrst::CCLKG_BURST_POLICY, clkrst::CCLKLP_BURST_POLICY] {
            let source = CclkSource::PllpOut0;
            self.clocks.registers().write_fields(
                policy,
                clkrst::CCLK_BURST_POLICY_CWAKEUP_IDLE_SOURCE.value(source)
                    | clkrst::CCLK_BURST_POLICY_CWAKEUP_RUN_SOURCE.value(source)
                    | clkrst::CCLK_BURST_POLICY_CWAKEUP_IRQ_SOURCE.value(source)
                    | clkrst::CCLK_BURST_POLICY_CWAKEUP_FIQ_SOURCE.value(source)
                    | clkrst::CCLK_BURST_POLICY_CPU_STATE.value(BurstState::Run),
            );
        }
        self.timer.wait_us(10);
    }

    #[doc(alias = "PowerOnCpu")]
    pub(crate) fn power_on_core(&self) {
        self.enable_partition(PowerPartition::Ce0);
        self.clocks.registers().write_fields(
            clkrst::RST_CPUG_CMPLX_CLR,
            clkrst::RST_CPUG_CMPLX_CLR_CLR_CPURESET0.value(Switch::Enable)
                | clkrst::RST_CPUG_CMPLX_CLR_CLR_CORERESET0.value(Switch::Enable),
        );
    }

    #[doc(alias = "EnableClusterPartition")]
    fn enable_partition(&self, partition: PowerPartition) {
        let power = self.power.registers();
        // The bit is the same in all registers below.
        let bit = partition.status().value(Power::On);
        if !power.has(pmc::PWRGATE_STATUS, bit) {
            power.write_fields(
                pmc::PWRGATE_TOGGLE,
                pmc::PWRGATE_TOGGLE_START.value(Switch::Enable)
                    | pmc::PWRGATE_TOGGLE_PARTID.value(partition as u32),
            );
        }
        wait_for(power, pmc::PWRGATE_STATUS, bit);
        power.write_fields(pmc::REMOVE_CLAMPING_CMD, bit);
        wait_while(power, pmc::CLAMP_STATUS, bit);
    }
}

/// Waits for a few cycles of the processor each time.
#[doc(alias = "SpinLoop")]
fn spin(count: u32) {
    for step in 0..count {
        black_box(step);
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Event;

    use super::*;
    use crate::testing::{Console, ICOSA, IOWA};

    const POLICY: u32 = 0x2000_4444;

    #[test]
    fn starts_the_cluster() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        let devices = console.devices(&mut memory);
        let clocks = devices.clocks.registers();
        clocks.preset(clkrst::CPU_SOFTRST_CTRL2, 0xABCD_EFFF);
        clocks.preset(clkrst::PLLX_BASE, 0x4000_0123);
        devices.mselect.preset(mselect::CONFIG, 0x0300_0001);
        console.pmc.preset(pmc::SCRATCH190, 0xFF);
        // One partition is on already.
        console.pmc.preset(pmc::PWRGATE_STATUS, 1);
        devices.initialize_cluster();

        let events = console.bus.take();
        // The bus driver polls each microsecond.
        let (i2c, others): (Vec<_>, Vec<_>) = events
            .into_iter()
            .partition(|event| matches!(event, Event::Write("i2c", ..) | Event::Wait(1)));
        assert!(!i2c.is_empty());
        let clkrst = |register, value| Event::Write("clkrst", register, value);
        let pmc = |register, value| Event::Write("pmc", register, value);
        assert_eq!(
            others,
            [
                clkrst(0x310, 1 << 9),
                clkrst(0x388, 0xABCD_E000),
                Event::Write("sb", 0x230, 0x7C01_2801),
                Event::Write("sb", 0x234, 0),
                clkrst(0x36C, 1 << 31),
                clkrst(0x374, 1 << 31),
                clkrst(0x330, 1 << 9),
                clkrst(0x314, 1 << 9),
                clkrst(0x3B4, 6),
                clkrst(0x440, 1 << 3),
                Event::Wait(2),
                clkrst(0x434, 1 << 3),
                Event::Write("mselect", 0, 0x3800_0001),
                clkrst(0x0E0, 0x123),
                pmc(0x818, 0xFE),
                pmc(0x020, 0),
                Event::Wait(10),
                Event::Write("gpio", 0x108, 4),
                Event::Write("gpio", 0x118, 4),
                Event::Write("gpio", 0x128, 0),
                Event::Write("pinmux", 0x3184, 0x11),
                Event::Write("pinmux", 0x30DC, 0x40),
                Event::Write("pinmux", 0x30E0, 0x40),
                clkrst(0x448, 1 << 27),
                clkrst(0x62C, 14),
                clkrst(0x630, 14),
                clkrst(0x328, 1 << 15),
                clkrst(0x308, 1 << 15),
                Event::Wait(5),
                clkrst(0x128, 4),
                clkrst(0x30C, 1 << 15),
                Event::Wait(2_000),
                pmc(0x034, 1),
                pmc(0x47C, 0),
                pmc(0x034, 1),
                clkrst(0x308, 1 << 15),
                clkrst(0x32C, 1 << 15),
                clkrst(0x44C, 1 << 27),
                Event::Write("flow", 0x040, 1),
                pmc(0x030, 1 << 8 | 15),
                pmc(0x034, 1 << 15),
                clkrst(0x29C, 1 << 31),
                Event::Wait(2),
                clkrst(0x320, 1),
                clkrst(0x440, 1),
                Event::Wait(10),
                clkrst(0x368, POLICY),
                clkrst(0x370, POLICY),
                Event::Wait(10),
                clkrst(0x454, 1 << 29),
            ]
        );
    }

    #[test]
    fn the_slow_cluster_needs_no_repair() {
        let console = Console::new(IOWA);
        let mut memory = console.sleep();
        let devices = console.devices(&mut memory);
        devices.flow.preset(flow_ctlr::BPMP_CLUSTER_CONTROL, 1);
        devices.repair_ram();
        assert!(console.bus.take().is_empty());
    }

    #[test]
    fn starts_the_first_core() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        console.devices(&mut memory).power_on_core();
        assert_eq!(
            console.bus.take_writes(),
            [
                ("pmc", 0x030, 1 << 8 | 14),
                ("pmc", 0x034, 1 << 14),
                ("clkrst", 0x454, 1 << 16 | 1),
            ]
        );
    }
}
