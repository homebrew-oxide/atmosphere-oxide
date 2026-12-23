// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The first setup of the console, which Nintendo's first boot loader does.

use ams_display::registers::dc;
use ams_exo_boot::key_slots;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_se::{KeySlotLock, SecurityEngine};
use ams_exo_soc::DmaMemory;
use ams_exo_soc::clkrst::Device;
use ams_exo_soc::fuse::{HardwareType, SocType};
use ams_exo_soc::pmic::Pmic;
use ams_reg::{FieldSet, Registers};
use ams_tegra::clkrst::{self as clk, ClkRst, Device as Bit, SclkSource};
use ams_tegra::{InvertedState, Power, Switch, ahb_arbc, apb_misc, i2s, mc, pmc, sysctr0, timer};
use ams_util::Timer;

use crate::platform::{Devices, Platform, THI_SLCG_OVERRIDE_LOW_A};

/// The frequency of the oscillator after its divider.
const CLOCK_FREQUENCY: u32 = 19_200_000;

fn on(devices: &[Bit]) -> FieldSet<ClkRst> {
    let none = FieldSet::new(0, 0);
    devices
        .iter()
        .fold(none, |set, device| set | device.value(Switch::Enable))
}

/// Does what the boot ROM leaves out after an exploit in its recovery mode.
#[doc(alias = "DoRcmWorkaround")]
fn finish_boot_rom<P: Platform>(
    devices: &Devices<P>,
    engine: &mut SecurityEngine<impl Registers<SecurityEngineBlock>, impl DmaMemory>,
    secure_boot_key: &[u8; 16],
    tzram: &mut [u8],
) {
    engine.set_aes_key(key_slots::SECURE_BOOT, secure_boot_key);
    engine.lock_aes_key_slot(key_slots::SECURE_BOOT, KeySlotLock::KEY_READ);
    engine.lock_aes_key_slot(key_slots::SECURE_STORAGE, KeySlotLock::KEY_READ);

    tzram.fill(0);

    let power = &devices.power;
    power.write(pmc::CRYPTO_OP, 0);
    // The reason for the boot.
    power.write(pmc::SCRATCH200, 0);
    power.write(pmc::CRYPTO_OP, 0);

    devices.bus.modify(
        ahb_arbc::AHB_SPARE_REG,
        ahb_arbc::AHB_SPARE_REG_OBS_OVERRIDE_EN.value(Switch::Disable)
            | ahb_arbc::AHB_SPARE_REG_APB2JTAG_OVERRIDE_EN.value(Switch::Disable),
    );
    power.clear_bits(pmc::SCRATCH49, 0x3);
}

/// Works around a fault of Erista that leaves some clocks running after the
/// memory self-test.
#[doc(alias = "DoMbistWorkaround")]
fn repair_clock_gates<P: Platform>(devices: &Devices<P>) {
    let clocks = devices.clocks.registers();

    // The registers of I2S need these clocks.
    clocks.modify(clk::CLK_OUT_ENB_V, on(&[Bit::AHUB]));
    clocks.modify(clk::CLK_OUT_ENB_Y, on(&[Bit::APE]));

    let sor1_mux = clk::CLK_SOURCE_SOR1_SOR1_CLK_SEL0.value(clk::ClkSourceSor1ClkSel0::Mux);
    clocks.modify(
        clk::CLK_SOURCE_SOR1,
        sor1_mux
            | clk::CLK_SOURCE_SOR1_SOR1_CLK_SEL1.value(clk::ClkSourceSor1ClkSel1::Sor1ClockSwitch),
    );
    clocks.modify(
        clk::PLLD_BASE,
        clk::PLLD_BASE_PLLD_ENABLE.value(Switch::Enable)
            | clk::PLLD_BASE_CSI_CLK_SRC.value(clk::PlldBaseCsiClkSrc::PllD),
    );

    let display = on(&[Bit::DISP1, Bit::HOST1X]);
    clocks.write_fields(clk::RST_DEV_Y_CLR, on(&[Bit::APE]));
    clocks.write_fields(clk::RST_DEV_X_CLR, on(&[Bit::VIC]));
    clocks.write_fields(clk::RST_DEV_L_CLR, display);
    devices.timer.wait_us(2);

    for (control, clock_gate) in [
        (i2s::I2S0_I2S_CTRL, i2s::I2S0_I2S_CG),
        (i2s::I2S1_I2S_CTRL, i2s::I2S1_I2S_CG),
        (i2s::I2S2_I2S_CTRL, i2s::I2S2_I2S_CG),
        (i2s::I2S3_I2S_CTRL, i2s::I2S3_I2S_CG),
        (i2s::I2S4_I2S_CTRL, i2s::I2S4_I2S_CG),
    ] {
        let master = i2s::I2S_I2S_CTRL_MASTER.value(Switch::Enable);
        devices.sound.modify(control, master);
        let ungated = i2s::I2S_I2S_CG_SLCG_ENABLE.value(false);
        devices.sound.modify(clock_gate, ungated);
    }
    // The override of the clock gates.
    devices.display.set_bits(dc::COM_DSC_TOP_CTL, 1 << 2);
    devices.compositor.set_bits(THI_SLCG_OVERRIDE_LOW_A, !0);
    devices.timer.wait_us(2);

    clocks.write_fields(clk::RST_DEV_Y_SET, on(&[Bit::APE]));
    clocks.write_fields(clk::RST_DEV_L_SET, display);
    clocks.write_fields(clk::RST_DEV_X_SET, on(&[Bit::VIC]));

    clocks.write_fields(clk::CLK_OUT_ENB_H, on(&[Bit::FUSE, Bit::PMC]));
    clocks.write_fields(
        clk::CLK_OUT_ENB_L,
        on(&[Bit::CACHE2, Bit::GPIO, Bit::TMR, Bit::RTC]),
    );
    clocks.write_fields(
        clk::CLK_OUT_ENB_U,
        on(&[
            Bit::CRAM2,
            Bit::IRAMD,
            Bit::IRAMC,
            Bit::IRAMB,
            Bit::IRAMA,
            Bit::CSITE,
        ]),
    );
    clocks.write_fields(
        clk::CLK_OUT_ENB_V,
        on(&[Bit::SE, Bit::SPDIF_DOUBLER, Bit::APB2APE, Bit::MSELECT]),
    );
    clocks.write_fields(
        clk::CLK_OUT_ENB_W,
        on(&[
            Bit::MC1,
            Bit::ENTROPY,
            Bit::PCIERX5,
            Bit::PCIERX4,
            Bit::PCIERX3,
            Bit::PCIERX2,
            Bit::PCIERX1,
            Bit::PCIERX0,
        ]),
    );
    clocks.write_fields(
        clk::CLK_OUT_ENB_X,
        on(&[
            Bit::PLLG_REF,
            Bit::DBGAPB,
            Bit::GPU,
            Bit::MC_BBC,
            Bit::MC_CPU,
            Bit::MC_CBPA,
            Bit::MC_CAPA,
        ]),
    );
    clocks.write_fields(clk::CLK_OUT_ENB_Y, on(&[Bit::MC_CDPA, Bit::MC_CCPA]));

    for register in [
        clk::LVL2_CLK_GATE_OVRA,
        clk::LVL2_CLK_GATE_OVRB,
        clk::LVL2_CLK_GATE_OVRC,
        clk::LVL2_CLK_GATE_OVRD,
        clk::LVL2_CLK_GATE_OVRE,
    ] {
        clocks.write(register, 0);
    }

    clocks.modify(
        clk::PLLD_BASE,
        clk::PLLD_BASE_PLLD_BYPASS.value(Switch::Disable)
            | clk::PLLD_BASE_PLLD_ENABLE.value(Switch::Disable)
            | clk::PLLD_BASE_PLLD_REF_DIS.value(clk::PllReference::RefEnable)
            | clk::PLLD_BASE_CSI_CLK_SRC.value(clk::PlldBaseCsiClkSrc::Brick),
    );
    clocks.modify(
        clk::CLK_SOURCE_SOR1,
        sor1_mux | clk::CLK_SOURCE_SOR1_SOR1_CLK_SEL1.value(clk::ClkSourceSor1ClkSel1::SafeClock),
    );
    clocks.modify(
        clk::CLK_SOURCE_VI,
        clk::CLK_SOURCE_VI_VI_CLK_SRC.value(clk::ClkSourceViClkSrc::PllpOut0),
    );
    clocks.modify(
        clk::CLK_SOURCE_HOST1X,
        clk::CLK_SOURCE_HOST1X_HOST1X_CLK_SRC.value(clk::ClkSourceHost1xClkSrc::PllpOut0),
    );
    clocks.modify(
        clk::CLK_SOURCE_NVENC,
        clk::CLK_SOURCE_NVENC_NVENC_CLK_SRC.value(clk::ClkSourceNvencClkSrc::PllpOut0),
    );
}

/// Turns on the path from the buses of the devices to the internal memory.
#[doc(alias = "EnableArc")]
fn enable_internal_memory_access<P: Platform>(devices: &Devices<P>) {
    let clocks = devices.clocks.registers();
    clocks.modify(
        clk::CLK_SOURCE_EMC,
        clk::CLK_SOURCE_EMC_EMC_2X_CLK_SRC.value(clk::ClkSourceEmc2xClkSrc::PllpOut0),
    );
    clocks.modify(clk::CLK_ENB_H_SET, on(&[Bit::EMC]));
    clocks.modify(clk::CLK_ENB_H_SET, on(&[Bit::MEM]));
    clocks.modify(clk::CLK_ENB_X_SET, on(&[Bit::EMC_DLL]));
    clocks.write_fields(clk::RST_DEV_H_CLR, on(&[Bit::EMC, Bit::MEM]));
    devices.timer.wait_us(5);

    clocks.modify(
        clk::LVL2_CLK_GATE_OVRD,
        clk::LVL2_CLK_GATE_OVRD_ARC_CLK_OVR_ON.value(Power::On),
    );
    let controller = &devices.memory_controller;
    controller.modify(
        mc::IRAM_REG_CTRL,
        mc::IRAM_REG_CTRL_IRAM_CFG_WRITE_ACCESS.value(InvertedState::Enabled),
    );
    // Everything below the DRAM.
    controller.write(mc::IRAM_BOM, 0x4000_0000);
    controller.write(mc::IRAM_TOM, 0x8000_0000);
    // The settings take effect with a read.
    controller.read(mc::IRAM_REG_CTRL);
}

#[doc(alias = "InitializeClock")]
fn setup_clocks<P: Platform>(devices: &Devices<P>) {
    const DRIVE_STRENGTH: u32 = 7;
    let clocks = devices.clocks.registers();
    let power = &devices.power;

    clocks.modify(
        clk::SPARE_REG0,
        clk::SPARE_REG0_CLK_M_DIVISOR.value(clk::SpareReg0ClkMDivisor::ClkMDivisor2),
    );
    devices
        .system_counter
        .write(sysctr0::CNTFID0, CLOCK_FREQUENCY);
    // A microsecond is 96 / 5 cycles.
    devices.timer_registers.write_fields(
        timer::TIMERUS_USEC_CFG,
        timer::USEC_CFG_USEC_DIVIDEND.value(5 - 1) | timer::USEC_CFG_USEC_DIVISOR.value(96 - 1),
    );

    clocks.write_fields(
        clk::OSC_CTRL,
        clk::OSC_CTRL_OSC_FREQ.value(clk::OscCtrlOscFreq::Osc38p4)
            | clk::OSC_CTRL_XOE.value(Switch::Enable)
            | clk::OSC_CTRL_XOFS.value(DRIVE_STRENGTH),
    );
    // The same after sleep.
    power.modify(
        pmc::OSC_EDPD_OVER,
        pmc::OSC_EDPD_OVER_XOFS.value(DRIVE_STRENGTH),
    );
    power.modify(
        pmc::OSC_EDPD_OVER,
        pmc::OSC_EDPD_OVER_OSC_CTRL_SELECT.value(pmc::OscEdpdOverOscCtrlSelect::Pmc),
    );
    power.modify(
        pmc::CNTRL2,
        pmc::CNTRL2_HOLD_CKE_LOW_EN.value(Switch::Enable),
    );
    // Nintendo writes this to the PMC by mistake.
    devices.apb_misc.modify(
        apb_misc::GP_ASDBGREG,
        apb_misc::GP_ASDBGREG_CFG2TMC_RAM_SVOP_PDP.value(2),
    );

    clocks.write_fields(clk::CLK_SYSTEM_RATE, clk::CLK_SYSTEM_RATE_AHB_RATE.value(1));
    clocks.modify(
        clk::PLLMB_BASE,
        clk::PLLMB_BASE_PLLMB_ENABLE.value(Switch::Disable),
    );
    power.modify(
        pmc::TSC_MULT,
        pmc::TSC_MULT_MULT_VAL.value(CLOCK_FREQUENCY * 16 / 32768),
    );

    clocks.write_fields(
        clk::SCLK_BURST_POLICY,
        clk::SCLK_BURST_POLICY_SYS_STATE.value(clk::BurstState::Run)
            | system_clock_source(SclkSource::PllpOut2),
    );
    // Divides by one, and interrupts do not change that.
    clocks.write_fields(
        clk::SUPER_SCLK_DIVIDER,
        clk::SUPER_SCLK_DIVIDER_SUPER_SDIV_ENB.value(Switch::Enable),
    );
    clocks.write_fields(clk::CLK_SYSTEM_RATE, clk::CLK_SYSTEM_RATE_APB_RATE.value(2));
}

fn system_clock_source(source: SclkSource) -> FieldSet<ClkRst> {
    clk::SCLK_BURST_POLICY_SWAKEUP_FIQ_SOURCE.value(source)
        | clk::SCLK_BURST_POLICY_SWAKEUP_IRQ_SOURCE.value(source)
        | clk::SCLK_BURST_POLICY_SWAKEUP_RUN_SOURCE.value(source)
        | clk::SCLK_BURST_POLICY_SWAKEUP_IDLE_SOURCE.value(source)
}

#[doc(alias = "InitializePinmux")]
fn setup_pins<P: Platform>(devices: &Devices<P>, hardware_type: HardwareType) {
    devices.apb_misc.write(apb_misc::PP_PINMUX_GLOBAL_0, 0);
    devices.pins.setup_first(hardware_type);
    devices.pins.setup_i2c1();
    devices.pins.setup_i2c5();
    devices.pins.setup_uart_a();
    devices.pins.setup_volume_buttons();
    devices.pins.setup_home_button();
}

/// Sets up clocks, pins and voltages.
///
/// `tzram` is the memory of the secure world. It is only accessed if the boot
/// ROM did not get to its end.
#[doc(alias = "SecureInitialize")]
pub fn initialize<P: Platform>(
    devices: &Devices<P>,
    engine: &mut SecurityEngine<impl Registers<SecurityEngineBlock>, impl DmaMemory>,
    tzram: &mut [u8],
) {
    let soc_type = devices.fuses.soc_type();
    let hardware_type = devices.fuses.hardware_type();

    if soc_type == SocType::Erista {
        if let Some(key) = devices.fuses.secure_boot_key() {
            finish_boot_rom(devices, engine, &key, tzram);
        }
        repair_clock_gates(devices);
    }

    devices.clocks.enable_security_engine(soc_type);
    devices.clocks.set_fuse_visibility(true);
    devices.fuses.lock_programming();
    engine.initialize();

    enable_internal_memory_access(devices);
    setup_clocks(devices);
    setup_pins(devices, hardware_type);

    for device in [
        Device::UartA,
        Device::Cldvfs,
        Device::I2c1,
        Device::I2c5,
        Device::Tzram,
        // The data cache needs these two.
        Device::Cache2,
        Device::Cram2,
    ] {
        devices.clocks.enable(device);
    }

    devices.i2c5.initialize();
    let pmic = Pmic::new(&devices.i2c5);
    pmic.set_system_settings(soc_type);
    pmic.enable_vdd_core(soc_type);
    if hardware_type == HardwareType::Hoag {
        pmic.enable_ldo8();
    }
    devices.i2c1.initialize();

    let clocks = devices.clocks.registers();
    clocks.modify(
        clk::SCLK_BURST_POLICY,
        system_clock_source(SclkSource::PllpOut0),
    );

    if soc_type == SocType::Mariko {
        let power = &devices.power;
        power.modify(pmc::TZRAM_PWR_CNTRL, pmc::TZRAM_PWR_CNTRL_TZRAM_SD.value(0));
        power.write_fields(
            pmc::TZRAM_NON_SEC_DISABLE,
            pmc::TZRAM_NON_SEC_DISABLE_SD_WRITE.value(Power::On)
                | pmc::TZRAM_NON_SEC_DISABLE_SD_READ.value(Power::On),
        );
        power.write_fields(
            pmc::TZRAM_SEC_DISABLE,
            pmc::TZRAM_SEC_DISABLE_SD_WRITE.value(Power::On)
                | pmc::TZRAM_SEC_DISABLE_SD_READ.value(Power::On),
        );
    }

    clocks.modify(clk::RST_DEVICES_L, on(&[Bit::USBD]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Model, TestPlatform};

    /// Upstream sets the two pins of the volume buttons one after the other. The
    /// numbers are for one write with both.
    #[test]
    fn sets_the_console_up_like_upstream() {
        for (model, count, hash) in [
            (Model::Icosa, 218, 0xB402_835D_B601_5A36),
            (Model::Calcio, 130, 0x04F5_E3DB_81C1_6D20),
            (Model::Iowa, 136, 0xA069_BD80_FDCE_EF83),
            (Model::Hoag, 135, 0x7CF5_2952_1151_8618),
            (Model::Aula, 136, 0xA069_BD80_FDCE_EF83),
        ] {
            let platform = TestPlatform::new(model);
            let mut tzram = [0xAA; 0x20];
            initialize(&platform.devices(), &mut platform.engine(), &mut tzram);
            platform.check(count, hash);
            assert_eq!(tzram, [0xAA; 0x20]);
        }
    }

    #[test]
    fn hides_the_secure_boot_key() {
        const PRIVATE_KEY: u32 = 0x7000_F9A4;
        let platform = (0..4).fold(TestPlatform::new(Model::Icosa), |platform, index| {
            platform.preset(PRIVATE_KEY + index * 4, 0x1111_1111)
        });
        let mut tzram = [0xAA; 0x20];
        initialize(&platform.devices(), &mut platform.engine(), &mut tzram);
        platform.check(223, 0x3A2F_230F_F9EB_672B);
        assert_eq!(tzram, [0; 0x20]);

        let engine = &platform.engine_model;
        let slot = key_slots::SECURE_BOOT.index();
        assert_eq!(engine.aes_slot(slot).key[..16], [0x11; 16]);
    }
}
