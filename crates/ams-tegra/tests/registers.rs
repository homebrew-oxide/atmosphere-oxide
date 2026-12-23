// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_tegra::clkrst::{self, Bank, CclkSource, Device};
use ams_tegra::{Power, Switch, mc, pmc, pwm};

#[test]
fn device_registers() {
    let device = Device::UART_FST_MIPI_CAL;
    assert_eq!(device.bank(), Bank::X);
    assert_eq!(device.bank().clock_set(), clkrst::CLK_ENB_X_SET);
    assert_eq!(device.bank().reset(), clkrst::RST_DEVICES_X);
    assert_eq!(device.value(Switch::Enable).bits(), 1 << 17);
    assert_eq!(Device::PLLP_OUT_CPU.field().mask(), 1 << 31);
}

#[test]
fn fields() {
    let source = clkrst::CCLK_BURST_POLICY_CWAKEUP_IRQ_SOURCE;
    assert_eq!(source.value(CclkSource::PllxOut0).bits(), 14 << 8);
    assert_eq!(source.get(0xF00u32), CclkSource::DvfsCpuClkLj);
    assert_eq!(mc::IRAM_BOM_IRAM_BOM.mask(), 0xFFFF_F000);
    assert_eq!(mc::CLIENT_ACCESS3_SDMMCRAB.offset(), 3);
}

#[test]
fn channels_and_partitions() {
    assert_eq!(pwm::channel_csr(3).offset(), 0x30);
    let status = pmc::PowerPartition::Ve2.status();
    assert_eq!(status.value(Power::On).bits(), 1 << 29);
}
