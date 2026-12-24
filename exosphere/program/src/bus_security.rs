// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Protection of the devices, and address translation for their DMA.

use ams_common::TargetFirmware;
use ams_exo_boot::layout::PHYSICAL_DEVICE_SECURITY_ENGINE;
use ams_exo_soc::fuse::{HardwareType, SocType};
use ams_exo_soc::tsec::{Host1xSync, Kfuse, SecurityCoprocessor, Tsec};
use ams_reg::{Field, Registers};
use ams_tegra::ahb_arbc::{self as ahb, AhbArbc};
use ams_tegra::apb_misc::{self as apb, ApbMisc};
use ams_tegra::flow_ctlr::{self as flow, BpmpClusterControlActiveCluster};
use ams_tegra::mc::{self as mc, Mc, Security};
use ams_tegra::mselect::{self, Mselect};
use ams_tegra::{InvertedState, InvertedSwitch, Power, State, Switch, clkrst, pmc, timer};

use crate::Monitor;
use crate::platform::{MonitorTimer, Platform};

const fn mask(devices: &[Field<ApbMisc, Switch>]) -> u32 {
    let mut mask = 0;
    let mut index = 0;
    while index < devices.len() {
        mask |= devices[index].mask();
        index += 1;
    }
    mask
}

/// Returns the devices that only the secure world can use, one word for each
/// register.
fn secure_devices(target: TargetFirmware, hardware: HardwareType) -> [u32; 3] {
    const REG0: u32 = mask(&[
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_SATA_AUX_SECURITY_EN,
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_DTV_SECURITY_EN,
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_QSPI_SECURITY_EN,
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_SATA_SECURITY_EN,
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_LA_SECURITY_EN,
    ]);
    const REG1: u32 = mask(&[
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_SPI1_SECURITY_EN,
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_SPI2_SECURITY_EN,
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_SPI3_SECURITY_EN,
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_SPI5_SECURITY_EN,
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_SPI6_SECURITY_EN,
        apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_I2C6_SECURITY_EN,
    ]);
    const REG2: u32 = mask(&[apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG2_DDS_SECURITY_EN]);
    /// The manual of the SoC does not describe these.
    const REG2_UNDOCUMENTED: u32 = 0b11 << 4;

    if target <= TargetFirmware::V1_0_0 {
        return [REG0, REG1, REG2 | REG2_UNDOCUMENTED];
    }

    let mut reg0 = REG0 | mask(&[apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_SE_SECURITY_EN]);
    let mut reg1 = REG1;
    let mut reg2 = REG2
        | mask(&[
            apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG2_SDMMC3_SECURITY_EN,
            apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG2_DP2_SECURITY_EN,
        ]);
    match hardware {
        HardwareType::Hoag => {
            // It has no HDMI output.
            reg0 |= mask(&[apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_CEC_SECURITY_EN]);
            reg1 |= mask(&[apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_UART_B_SECURITY_EN]);
        }
        // These have no controllers, no battery and no game card slot.
        HardwareType::Calcio | HardwareType::Copper => {
            reg1 |= mask(&[
                apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_UART_B_SECURITY_EN,
                apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_UART_C_SECURITY_EN,
                apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_SPI4_SECURITY_EN,
                apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_I2C2_SECURITY_EN,
                apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_I2C3_SECURITY_EN,
            ]);
            reg2 |= mask(&[apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG2_SDMMC2_SECURITY_EN]);
        }
        // The original wants to protect I2C4 as well, but asks whether the console
        // is all of these at once, so the normal world keeps it.
        HardwareType::Icosa | HardwareType::Iowa | HardwareType::Aula | HardwareType::Undefined => {
        }
    }
    if !matches!(hardware, HardwareType::Icosa | HardwareType::Copper) {
        reg2 |= mask(&[
            apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG2_SE2_SECURITY_EN,
            apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG2_PKA1_SECURITY_EN,
            apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG2_FEK_SECURITY_EN,
        ]);
    }
    [reg0, reg1, reg2]
}

/// Limits what the DMA engines and the TSEC can do. The boot code and the wake
/// code do this before they turn the address translation on, so the registers
/// are an argument.
#[doc(alias = "SetupSocDmaControllers")]
pub fn setup_dma_controllers<T, K, H>(
    tsec: &SecurityCoprocessor<T, K, H>,
    bus: &impl Registers<AhbArbc>,
    mselect: &impl Registers<Mselect>,
) where
    T: Registers<Tsec>,
    K: Registers<Kfuse>,
    H: Registers<Host1xSync>,
{
    tsec.lock();

    bus.write(ahb::MASTER_SWID, u32::MAX);
    bus.write(ahb::MASTER_SWID_1, 0);

    mselect.modify(
        mselect::CONFIG,
        mselect::CONFIG_ERR_RESP_EN_SLAVE1.value(Switch::Disable)
            | mselect::CONFIG_ERR_RESP_EN_SLAVE2.value(Switch::Disable)
            | mselect::CONFIG_WRAP_TO_INCR_SLAVE0.value(Switch::Enable)
            | mselect::CONFIG_WRAP_TO_INCR_SLAVE1.value(Switch::Enable)
            | mselect::CONFIG_WRAP_TO_INCR_SLAVE2.value(Switch::Enable),
    );

    bus.modify(
        ahb::ARBITRATION_DISABLE,
        ahb::ARBITRATION_DISABLE_AHBDMA.value(InvertedSwitch::Disable)
            | ahb::ARBITRATION_DISABLE_USB.value(InvertedSwitch::Disable)
            | ahb::ARBITRATION_DISABLE_USB2.value(InvertedSwitch::Disable),
    );
    // The high priority group has the priority 7.
    bus.write(ahb::ARBITRATION_PRIORITY_CTRL, 7 << 29 | 1);
    // Writes to the secure memory must not be split.
    bus.write(ahb::GIZMO_TZRAM, 1 << 7);
    // Nintendo does this only on Mariko. It does no harm on Erista, and the
    // type of the SoC is not known yet.
    bus.modify(
        ahb::AHB_SPARE_REG,
        ahb::AHB_SPARE_REG_AHB_SPARE_REG.value(0xE0000),
    );
}

/// Makes the SMMU forget the page tables that it has read.
fn flush_smmu(registers: &impl Registers<Mc>) {
    // Each read makes sure that the write before it has arrived.
    registers.write(mc::SMMU_PTC_FLUSH_0, 0);
    registers.read(mc::SMMU_TLB_CONFIG);
    registers.write(mc::SMMU_TLB_FLUSH, 0);
    registers.read(mc::SMMU_TLB_CONFIG);
}

impl<P: Platform> Monitor<P> {
    /// Takes the registers away from the normal world that it does not need.
    #[doc(alias = "SetupSecureRegisters")]
    pub(crate) fn setup_secure_registers(&mut self) {
        self.devices.timer.registers().write_fields(
            timer::SHARED_TIMER_SECURE_CFG,
            timer::SHARED_TIMER_SECURE_CFG_TMR5.value(Switch::Enable)
                | timer::SHARED_TIMER_SECURE_CFG_TMR6.value(Switch::Enable)
                | timer::SHARED_TIMER_SECURE_CFG_TMR7.value(Switch::Enable)
                | timer::SHARED_TIMER_SECURE_CFG_TMR8.value(Switch::Enable)
                | timer::SHARED_TIMER_SECURE_CFG_WDT0.value(Switch::Enable)
                | timer::SHARED_TIMER_SECURE_CFG_WDT1.value(Switch::Enable)
                | timer::SHARED_TIMER_SECURE_CFG_WDT2.value(Switch::Enable)
                | timer::SHARED_TIMER_SECURE_CFG_WDT3.value(Switch::Enable),
        );

        // Nothing can switch to the Cortex-A53 cores after this.
        let flow_registers = self.devices.flow.registers();
        flow_registers.write_fields(
            flow::BPMP_CLUSTER_CONTROL,
            flow::BPMP_CLUSTER_CONTROL_ACTIVE_CLUSTER_LOCK.value(Switch::Enable)
                | flow::BPMP_CLUSTER_CONTROL_CLUSTER_SWITCH_ENABLE.value(Switch::Disable)
                | flow::BPMP_CLUSTER_CONTROL_ACTIVE_CLUSTER
                    .value(BpmpClusterControlActiveCluster::Fast),
        );
        flow_registers.write_fields(
            flow::FLOW_DBG_QUAL,
            flow::FLOW_DBG_QUAL_FIQ2CCPLEX_ENABLE.value(Switch::Enable),
        );

        self.devices.power.registers().write_fields(
            pmc::DPD_ENABLE,
            pmc::DPD_ENABLE_TSC_MULT_EN.value(Switch::Disable)
                | pmc::DPD_ENABLE_ON.value(Switch::Disable),
        );

        let registers = &self.devices.memory_controller;
        registers.write(mc::VIDEO_PROTECT_GPU_OVERRIDE_0, 1);
        registers.write(mc::VIDEO_PROTECT_GPU_OVERRIDE_1, 0);
        registers.write(mc::VIDEO_PROTECT_BOM, 0);
        registers.write(mc::VIDEO_PROTECT_SIZE_MB, 0);
        registers.write_fields(
            mc::VIDEO_PROTECT_REG_CTRL,
            mc::VIDEO_PROTECT_REG_CTRL_VIDEO_PROTECT_ALLOW_TZ_WRITE.value(State::Disabled)
                | mc::VIDEO_PROTECT_REG_CTRL_VIDEO_PROTECT_WRITE_ACCESS
                    .value(InvertedState::Disabled),
        );
        registers.write(mc::SEC_CARVEOUT_BOM, 0);
        registers.write(mc::SEC_CARVEOUT_SIZE_MB, 0);
        registers.write_fields(
            mc::SEC_CARVEOUT_REG_CTRL,
            mc::SEC_CARVEOUT_REG_CTRL_SEC_CARVEOUT_WRITE_ACCESS.value(InvertedState::Disabled),
        );
        registers.write(mc::MTS_CARVEOUT_BOM, 0);
        registers.write(mc::MTS_CARVEOUT_SIZE_MB, 0);
        registers.write(mc::MTS_CARVEOUT_ADR_HI, 0);
        registers.write_fields(
            mc::MTS_CARVEOUT_REG_CTRL,
            mc::MTS_CARVEOUT_REG_CTRL_MTS_CARVEOUT_WRITE_ACCESS.value(InvertedState::Disabled),
        );
        registers.write(mc::SECURITY_CFG0, 0);
        registers.write(mc::SECURITY_CFG1, 0);
        registers.write_fields(
            mc::SECURITY_CFG3,
            mc::SECURITY_CFG3_SECURITY_BOM_HI.value(3),
        );

        self.setup_unused_carveouts();

        let secmon = &self.context.secmon;
        let devices = secure_devices(secmon.target_firmware(), secmon.hardware_type());
        let first = apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_0;
        for (index, devices) in devices.into_iter().enumerate() {
            self.devices.apb_misc.write(first.add(index * 4), devices);
        }
    }

    /// Turns the address translation for devices on.
    #[doc(alias = "SetupSmmu")]
    pub(crate) fn setup_smmu(&self) {
        let registers = &self.devices.memory_controller;
        for &enable in &[
            mc::SMMU_TRANSLATION_ENABLE_0,
            mc::SMMU_TRANSLATION_ENABLE_1,
            mc::SMMU_TRANSLATION_ENABLE_2,
            mc::SMMU_TRANSLATION_ENABLE_3,
            mc::SMMU_TRANSLATION_ENABLE_4,
        ] {
            registers.write(enable, u32::MAX);
        }

        // Older kernels write to the memory controller without the help of the
        // monitor, so they need access to all address spaces.
        if self.target_firmware() >= TargetFirmware::V4_0_0 {
            registers.write_fields(
                mc::SMMU_ASID_SECURITY,
                mc::SMMU_ASID_SECURITY_SECURE_ASIDS_1.value(Security::Secure)
                    | mc::SMMU_ASID_SECURITY_SECURE_ASIDS_2.value(Security::Secure)
                    | mc::SMMU_ASID_SECURITY_SECURE_ASIDS_3.value(Security::Secure),
            );
        } else {
            registers.write(mc::SMMU_ASID_SECURITY, 0);
        }
        for &security in &[
            mc::SMMU_ASID_SECURITY_1,
            mc::SMMU_ASID_SECURITY_2,
            mc::SMMU_ASID_SECURITY_3,
            mc::SMMU_ASID_SECURITY_4,
            mc::SMMU_ASID_SECURITY_5,
            mc::SMMU_ASID_SECURITY_6,
            mc::SMMU_ASID_SECURITY_7,
        ] {
            registers.write(security, 0);
        }

        registers.write(mc::SMMU_PTB_ASID, 0);
        registers.write(mc::SMMU_PTB_DATA, 0);
        registers.write_fields(
            mc::SMMU_TLB_CONFIG,
            mc::SMMU_TLB_CONFIG_TLB_HIT_UNDER_MISS.value(Switch::Enable)
                | mc::SMMU_TLB_CONFIG_TLB_ROUND_ROBIN_ARBITRATION.value(Switch::Enable)
                | mc::SMMU_TLB_CONFIG_TLB_ACTIVE_LINES.value(0x30),
        );
        registers.write_fields(
            mc::SMMU_PTC_CONFIG,
            mc::SMMU_PTC_CONFIG_PTC_CACHE_ENABLE.value(Switch::Enable)
                | mc::SMMU_PTC_CONFIG_PTC_REQ_LIMIT.value(8)
                | mc::SMMU_PTC_CONFIG_PTC_INDEX_MAP.value(0x3F),
        );
        registers.read(mc::SMMU_TLB_CONFIG);
        flush_smmu(registers);
        registers.write_fields(
            mc::SMMU_CONFIG,
            mc::SMMU_CONFIG_SMMU_ENABLE.value(Switch::Enable),
        );
        registers.read(mc::SMMU_TLB_CONFIG);
    }

    /// Stops the boot processor from reaching DRAM. Its address space has a page
    /// table that allows nothing.
    #[doc(alias = "EnableBpmpSmmu")]
    pub(crate) fn enable_bpmp_smmu(&self) {
        const ASID: u32 = 1;
        let registers = &self.devices.memory_controller;
        registers.write_fields(
            mc::SMMU_PTB_ASID,
            mc::SMMU_PTB_ASID_CURRENT_ASID.value(ASID),
        );
        let table = (PHYSICAL_DEVICE_SECURITY_ENGINE.start() >> 12) as u32;
        registers.write_fields(
            mc::SMMU_PTB_DATA,
            mc::SMMU_PTB_DATA_ASID_PDE_BASE.value(table)
                | mc::SMMU_PTB_DATA_ASID_NONSECURE.value(Switch::Disable)
                | mc::SMMU_PTB_DATA_ASID_WRITABLE.value(Switch::Disable)
                | mc::SMMU_PTB_DATA_ASID_READABLE.value(Switch::Disable),
        );
        registers.write_fields(
            mc::SMMU_AVPC_ASID,
            mc::SMMU_AVPC_ASID_AVPC_SMMU_ENABLE.value(Switch::Enable)
                | mc::SMMU_AVPC_ASID_AVPC_ASID.value(ASID),
        );
        registers.write_fields(
            mc::SMMU_PPCS1_ASID,
            mc::SMMU_PPCS1_ASID_PPCS1_SMMU_ENABLE.value(Switch::Enable)
                | mc::SMMU_PPCS1_ASID_PPCS1_ASID.value(ASID),
        );
        flush_smmu(registers);
    }

    /// Stops the redirection of IRAM accesses to DRAM.
    #[doc(alias = "DisableArc")]
    pub(crate) fn disable_arc(&self) {
        let registers = &self.devices.memory_controller;
        registers.write_fields(mc::IRAM_BOM, mc::IRAM_BOM_IRAM_BOM.value(u32::MAX));
        registers.write_fields(mc::IRAM_TOM, mc::IRAM_TOM_IRAM_TOM.value(0));
        registers.modify(
            mc::IRAM_REG_CTRL,
            mc::IRAM_REG_CTRL_IRAM_CFG_WRITE_ACCESS.value(InvertedState::Disabled),
        );
        self.devices.clocks.registers().modify(
            clkrst::LVL2_CLK_GATE_OVRD,
            clkrst::LVL2_CLK_GATE_OVRD_ARC_CLK_OVR_ON.value(Power::Off),
        );
        registers.read(mc::IRAM_REG_CTRL);
    }

    /// Makes the memory controller refuse accesses that bypass the SMMU, unless
    /// they are for a carveout. Only Mariko can do so.
    #[doc(alias = "DisableUntranslatedDeviceMemoryAccess")]
    pub(crate) fn disable_untranslated_access(&self) {
        if self.context.secmon.soc_type() == SocType::Mariko {
            self.devices.memory_controller.write_fields(
                mc::UNTRANSLATED_REGION_CHECK,
                mc::UNTRANSLATED_REGION_CHECK_UNTRANSLATED_REGION_CHECK_ACCESS
                    .value(InvertedState::Disabled)
                    | mc::UNTRANSLATED_REGION_CHECK_REQUIRE_UNTRANSLATED_CLIENTS_HIT_CARVEOUT
                        .value(State::Enabled)
                    | mc::UNTRANSLATED_REGION_CHECK_REQUIRE_UNTRANSLATED_GPU_HIT_CARVEOUT
                        .value(State::Enabled),
            );
        }
    }

    /// Takes the power management controller and the memory controller away from
    /// the normal world. Its older kernels still need them.
    #[doc(alias = "SetupPmcAndMcSecure")]
    pub fn setup_pmc_and_mc_secure(&self) {
        let target = self.target_firmware();
        let registers = &self.devices.apb_misc;
        if target >= TargetFirmware::V2_0_0 {
            registers.modify(
                apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_0,
                apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_PMC_SECURITY_EN
                    .value(Switch::Enable),
            );
        }
        if target >= TargetFirmware::V4_0_0 {
            registers.modify(
                apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_0,
                apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_MC0_SECURITY_EN
                    .value(Switch::Enable)
                    | apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_MC1_SECURITY_EN
                        .value(Switch::Enable)
                    | apb::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG1_MCB_SECURITY_EN
                        .value(Switch::Enable),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Bus;

    use super::*;
    use crate::testing::Setup;

    #[test]
    fn protects_what_the_hardware_does_not_use() {
        let current = TargetFirmware::CURRENT;
        let icosa = [0x50_4244, 0x8370_0000, 0x304];
        assert_eq!(secure_devices(current, HardwareType::Icosa), icosa);
        let iowa = [0x50_4244, 0x8370_0000, 0x38_0304];
        assert_eq!(secure_devices(current, HardwareType::Iowa), iowa);
        assert_eq!(secure_devices(current, HardwareType::Aula), iowa);
        let hoag = [0x150_4244, 0x8370_2000, 0x38_0304];
        assert_eq!(secure_devices(current, HardwareType::Hoag), hoag);
        let calcio = [0x50_4244, 0x9BF0_6000, 0x38_0306];
        assert_eq!(secure_devices(current, HardwareType::Calcio), calcio);
        let copper = [0x50_4244, 0x9BF0_6000, 0x306];
        assert_eq!(secure_devices(current, HardwareType::Copper), copper);
        let first = [0x50_0244, 0x8370_0000, 0x130];
        assert_eq!(
            secure_devices(TargetFirmware::V1_0_0, HardwareType::Icosa),
            first
        );
    }

    #[test]
    fn sets_the_smmu_up() {
        let setup = Setup::erista();
        setup.bus.take();
        setup.monitor.setup_smmu();
        let writes = setup.bus.take_writes();
        assert_eq!(writes[0], ("mc", 0x228, u32::MAX));
        assert_eq!(writes[5], ("mc", 0x38, 0b1110));
        assert_eq!(writes[15], ("mc", 0x14, 0x3000_0030));
        assert_eq!(writes[16], ("mc", 0x18, 0x2800_003F));
        assert_eq!(writes[19], ("mc", 0x10, 1));
        assert_eq!(writes.len(), 20);

        setup.monitor.enable_bpmp_smmu();
        let writes = setup.bus.take_writes();
        assert_eq!(writes[1], ("mc", 0x20, 0x7_0012));
        assert_eq!(writes[2], ("mc", 0x23C, 0x8000_0001));
        assert_eq!(writes[3], ("mc", 0x298, 0x8000_0001));
    }

    #[test]
    fn limits_dma_before_anything_else() {
        let bus = Bus::new();
        let tsec =
            SecurityCoprocessor::new(bus.block("tsec"), bus.block("kfuse"), bus.block("host1x"));
        setup_dma_controllers(&tsec, &bus.block("ahb"), &bus.block("mselect"));
        let writes = bus.take_writes();
        let tail = &writes[writes.len() - 7..];
        let expected = [
            ("ahb", 0x18, u32::MAX),
            ("ahb", 0x38, 0),
            ("mselect", 0, 0x3800_0000),
            ("ahb", 0x4, 1 << 5 | 1 << 6 | 1 << 18),
            ("ahb", 0x8, 0xE000_0001),
            ("ahb", 0x54, 0x80),
            ("ahb", 0x110, 0xE000_0000),
        ];
        assert_eq!(tail, expected);
        assert!(
            writes[..writes.len() - 7]
                .iter()
                .all(|write| write.0 == "host1x")
        );
    }
}
