// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The start of the main processor.

use ams_exo_soc::clkrst::Device;
use ams_exo_soc::pmic::Pmic;
use ams_reg::Registers;
use ams_tegra::clkrst as clk;
use ams_tegra::flow_ctlr::{self as flow, BpmpClusterControlActiveCluster, RamRepairSts};
use ams_tegra::pmc::{self, Pmc, PowerPartition};
use ams_tegra::{InvertedSwitch, Power, Switch, evp, sb};
use ams_util::Timer;

use crate::platform::{Devices, Platform};

const PARTITION_TIMEOUT_US: u32 = 5000;

/// The dividers of PLLX.
const PLLX_DIVIDERS: u32 = 0x0040_4E02;

/// Waits for the condition, but goes on after a while.
fn wait_for(timer: &impl Timer, condition: impl Fn() -> bool) -> bool {
    for _ in 0..=PARTITION_TIMEOUT_US {
        if condition() {
            return true;
        }
        timer.wait_us(1);
    }
    false
}

#[doc(alias = "PowerOnPartition")]
fn power_on(power: &impl Registers<Pmc>, timer: &impl Timer, partition: PowerPartition) {
    let is_on = || power.has(pmc::PWRGATE_STATUS, partition.status().value(Power::On));
    if is_on() {
        return;
    }
    let idle = pmc::PWRGATE_TOGGLE_START.value(Switch::Disable);
    if !wait_for(timer, || power.has(pmc::PWRGATE_TOGGLE, idle)) {
        return;
    }
    power.write_fields(
        pmc::PWRGATE_TOGGLE,
        pmc::PWRGATE_TOGGLE_PARTID.value(partition as u32)
            | pmc::PWRGATE_TOGGLE_START.value(Switch::Enable),
    );
    wait_for(timer, is_on);
}

fn enable_clock<P: Platform>(devices: &Devices<P>) {
    let clocks = devices.clocks.registers();
    let enabled = clk::PLLX_BASE_PLLX_ENABLE.value(Switch::Enable);
    if !clocks.has(clk::PLLX_BASE, enabled) {
        clocks.modify(clk::PLLX_MISC3, clk::PLLX_MISC3_PLLX_IDDQ.value(0));
        devices.timer.wait_us(2);

        // With the bypass first.
        clocks.write(clk::PLLX_BASE, 1 << 31 | PLLX_DIVIDERS);
        clocks.write(clk::PLLX_BASE, PLLX_DIVIDERS);
        let lock = clk::PLLX_MISC_PLLX_LOCK_ENABLE.value(Switch::Enable);
        clocks.modify(clk::PLLX_MISC, lock);
        clocks.write(clk::PLLX_BASE, enabled.bits() | PLLX_DIVIDERS);
    }
    let locked = clk::PLLX_BASE_PLLX_LOCK.value(clk::PllLock::Lock);
    while !clocks.has(clk::PLLX_BASE, locked) {}

    // A divider of 4.
    clocks.modify(
        clk::CLK_SOURCE_MSELECT,
        clk::CLK_SOURCE_MSELECT_MSELECT_CLK_SRC.value(clk::ClkSourceMselectClkSrc::PllpOut0)
            | clk::CLK_SOURCE_MSELECT_MSELECT_CLK_DIVISOR.value(6),
    );
    clocks.modify(
        clk::CLK_OUT_ENB_V,
        clk::Device::MSELECT.value(Switch::Enable),
    );

    let source = clk::CclkSource::PllxOut0Lj;
    clocks.write_fields(
        clk::CCLK_BURST_POLICY,
        clk::CCLK_BURST_POLICY_CWAKEUP_IDLE_SOURCE.value(source)
            | clk::CCLK_BURST_POLICY_CWAKEUP_RUN_SOURCE.value(source)
            | clk::CCLK_BURST_POLICY_CWAKEUP_IRQ_SOURCE.value(source)
            | clk::CCLK_BURST_POLICY_CWAKEUP_FIQ_SOURCE.value(source)
            | clk::CCLK_BURST_POLICY_CPU_STATE.value(clk::BurstState::Run),
    );
    // Divides by one, and interrupts do not change that.
    clocks.write_fields(
        clk::SUPER_CCLK_DIVIDER,
        clk::SUPER_CCLK_DIVIDER_SUPER_CDIV_ENB.value(Switch::Enable),
    );
    clocks.write_fields(clk::CLK_ENB_V_SET, clk::Device::CPUG.value(Switch::Enable));
}

/// Powers the first core and sets where it starts, but leaves it in reset.
#[doc(alias = "SetupCpu")]
pub fn setup<P: Platform>(devices: &Devices<P>, entry_point: u32) {
    devices.flow.modify(
        flow::BPMP_CLUSTER_CONTROL,
        flow::BPMP_CLUSTER_CONTROL_ACTIVE_CLUSTER.value(BpmpClusterControlActiveCluster::Fast),
    );
    Pmic::new(&devices.i2c5).enable_vdd_cpu(devices.fuses.regulator());
    enable_clock(devices);
    devices.clocks.enable(Device::CoreSight);

    // The hardware needs this instead of the default.
    devices.clocks.registers().modify(
        clk::CPU_SOFTRST_CTRL2,
        clk::CPU_SOFTRST_CTRL2_CAR2PMC_CPU_ACK_WIDTH.value(0),
    );

    for partition in [
        PowerPartition::Crail,
        PowerPartition::C0nc,
        PowerPartition::Ce0,
    ] {
        power_on(&devices.power, &devices.timer, partition);
    }

    devices
        .flow
        .write_fields(flow::RAM_REPAIR, flow::RAM_REPAIR_REQ.value(Switch::Enable));
    let repaired = flow::RAM_REPAIR_STS.value(RamRepairSts::Done);
    while !devices.flow.has(flow::RAM_REPAIR, repaired) {}

    devices.vectors.write(evp::CPU_RESET_VECTOR, 0);
    // The lowest bit selects AArch64.
    devices
        .secure_boot
        .write(sb::AA64_RESET_LOW, entry_point | 1);
    devices.secure_boot.write(sb::AA64_RESET_HIGH, 0);
    devices.secure_boot.write_fields(
        sb::CSR,
        sb::CSR_NS_RST_VEC_WR_DIS.value(InvertedSwitch::Disable),
    );
    devices.secure_boot.read(sb::CSR);
}

/// Takes the first core out of reset.
///
/// Unlike Nintendo's boot loader, it does not turn on
/// `CPU_STRICT_TZ_APERTURE_CHECK`.
#[doc(alias = "StartCpu")]
pub fn start<P: Platform>(devices: &Devices<P>) {
    let clocks = devices.clocks.registers();
    clocks.modify(
        clk::RST_DEVICES_V,
        clk::Device::MSELECT.value(Switch::Disable),
    );
    clocks.write_fields(
        clk::RST_CPUG_CMPLX_CLR,
        clk::RST_CPUG_CMPLX_CLR_CLR_NONCPURESET.value(Switch::Enable),
    );
    clocks.write_fields(
        clk::RST_CPUG_CMPLX_CLR,
        clk::RST_CPUG_CMPLX_CLR_CLR_CPURESET0.value(Switch::Enable)
            | clk::RST_CPUG_CMPLX_CLR_CLR_CORERESET0.value(Switch::Enable)
            | clk::RST_CPUG_CMPLX_CLR_CLR_PRESETDBG.value(Switch::Enable)
            | clk::RST_CPUG_CMPLX_CLR_CLR_L2RESET.value(Switch::Enable),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Model, TestPlatform};

    const ENTRY_POINT: u32 = 0x4003_0000;
    const PLLX_BASE: u32 = 0x6000_60E0;
    const ODM_WORD_28: u32 = 0x7000_FA40;

    #[test]
    fn sets_the_processor_up_like_upstream() {
        for (model, regulator, pllx, count, hash) in [
            (Model::Icosa, 0, 0, 65, 0x83B2_DEFF_57E4_796C),
            (Model::Iowa, 0, 0, 45, 0x8423_B795_8951_F459),
            (Model::Iowa, 1, 0, 45, 0x7B11_61AE_D111_C069),
            (Model::Icosa, 0, 0x4800_0000, 59, 0xC371_25A2_C4D4_C5D8),
        ] {
            let platform = TestPlatform::new(model)
                .preset(ODM_WORD_28, regulator)
                .preset(PLLX_BASE, pllx);
            setup(&platform.devices(), ENTRY_POINT);
            platform.check(count, hash);
        }
    }

    #[test]
    fn starts_the_processor_like_upstream() {
        let platform = TestPlatform::new(Model::Icosa);
        start(&platform.devices());
        platform.check(3, 0xC9A2_947A_EE62_2B32);
    }

    #[test]
    fn gives_up_on_a_partition_that_stays_off() {
        let platform = TestPlatform::new(Model::Icosa);
        let devices = platform.devices();
        devices.power.on_write(pmc::PWRGATE_TOGGLE, |_| 0);
        power_on(&devices.power, &devices.timer, PowerPartition::Ce0);
        assert_eq!(platform.bus.take_writes(), [("pmc", 0x30, 0x10E)]);
    }
}
