// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Access to registers that the kernel needs from devices of the monitor.

use ams_common::TargetFirmware;
use ams_exo_boot::layout::{
    MemoryRegion, PHYSICAL_DEVICE_MEMORY_CONTROLLER, PHYSICAL_DEVICE_MEMORY_CONTROLLER0,
    PHYSICAL_DEVICE_MEMORY_CONTROLLER1, PHYSICAL_DEVICE_PMC,
};
use ams_reg::{Block, Register, Registers};
use ams_tegra::{mc, pmc};
use ams_util::align::is_aligned_u64;

use super::{Arguments, CallError, ensure};
use crate::Monitor;
use crate::platform::Platform;

/// A set bit for each register of a block that the normal world can use.
struct AccessTable([u32; 32]);

impl AccessTable {
    /// The registers must be in order.
    const fn new<B: Block>(registers: &[Register<B>]) -> Self {
        let mut table = [0; 32];
        let mut index = 0;
        while index < registers.len() {
            let offset = registers[index].offset();
            assert!(index == 0 || registers[index - 1].offset() < offset);
            let word = offset / 4;
            table[word / 32] |= 1 << (word % 32);
            index += 1;
        }
        Self(table)
    }

    /// Returns the offset of a register that the normal world can use.
    #[doc(alias = "IsAccessAllowed")]
    fn find(&self, block: &MemoryRegion, address: u64) -> Option<usize> {
        let offset = usize::try_from(address.checked_sub(block.start())?).ok()?;
        let word = offset / 4;
        let is_allowed = self.0.get(word / 32)? & 1 << (word % 32) != 0;
        is_allowed.then_some(offset)
    }
}

#[rustfmt::skip]
static PMC_REGISTERS: AccessTable = AccessTable::new(&[
    pmc::CNTRL,
    pmc::WAKE_MASK,
    pmc::WAKE_LVL,
    pmc::WAKE_STATUS,
    pmc::DPD_PADS_ORIDE,
    pmc::DPD_SAMPLE,
    pmc::CLAMP_STATUS,
    pmc::PWRGATE_TOGGLE,
    pmc::REMOVE_CLAMPING_CMD,
    pmc::PWRGATE_STATUS,
    pmc::PWRGOOD_TIMER,
    pmc::BLINK_TIMER,
    pmc::NO_IOPOWER,
    pmc::PWR_DET,
    pmc::AUTO_WAKE_LVL_MASK,
    pmc::WAKE_DELAY,
    pmc::PWR_DET_VAL,
    pmc::WAKE2_MASK,
    pmc::WAKE2_LVL,
    pmc::WAKE2_STATUS,
    pmc::AUTO_WAKE2_LVL_MASK,
    pmc::CLK_OUT_CNTRL,
    pmc::IO_DPD_REQ,
    pmc::IO_DPD_STATUS,
    pmc::IO_DPD2_REQ,
    pmc::IO_DPD2_STATUS,
    pmc::SEL_DPD_TIM,
    pmc::TSC_MULT,
    pmc::GPU_RG_CNTRL,
    pmc::CNTRL2,
    pmc::WAKE_DEBOUNCE_EN,
]);

#[rustfmt::skip]
static MC_REGISTERS: AccessTable = AccessTable::new(&[
    mc::INTSTATUS,
    mc::INTMASK,
    mc::ERR_STATUS,
    mc::ERR_ADR,
    mc::SMMU_CONFIG,
    mc::SMMU_PTB_ASID,
    mc::SMMU_PTB_DATA,
    mc::SMMU_TLB_FLUSH,
    mc::SMMU_PTC_FLUSH_0,
    mc::EMEM_CFG,
    mc::EMEM_ADR_CFG,
    mc::EMEM_ARB_CFG,
    mc::EMEM_ARB_OUTSTANDING_REQ,
    mc::EMEM_ARB_TIMING_RCD,
    mc::EMEM_ARB_TIMING_RP,
    mc::EMEM_ARB_TIMING_RC,
    mc::EMEM_ARB_TIMING_RAS,
    mc::EMEM_ARB_TIMING_FAW,
    mc::EMEM_ARB_TIMING_RRD,
    mc::EMEM_ARB_TIMING_RAP2PRE,
    mc::EMEM_ARB_TIMING_WAP2PRE,
    mc::EMEM_ARB_TIMING_R2R,
    mc::EMEM_ARB_TIMING_W2W,
    mc::EMEM_ARB_TIMING_R2W,
    mc::EMEM_ARB_TIMING_W2R,
    mc::EMEM_ARB_MISC2,
    mc::EMEM_ARB_DA_TURNS,
    mc::EMEM_ARB_DA_COVERS,
    mc::EMEM_ARB_MISC0,
    mc::EMEM_ARB_MISC1,
    mc::EMEM_ARB_RING1_THROTTLE,
    mc::CLIENT_HOTRESET_CTRL,
    mc::CLIENT_HOTRESET_STATUS,
    mc::SMMU_AFI_ASID,
    mc::SMMU_DC_ASID,
    mc::SMMU_DCB_ASID,
    mc::SMMU_HC_ASID,
    mc::SMMU_HDA_ASID,
    mc::SMMU_ISP2_ASID,
    mc::SMMU_MSENC_NVENC_ASID,
    mc::SMMU_NV_ASID,
    mc::SMMU_NV2_ASID,
    mc::SMMU_PPCS_ASID,
    mc::SMMU_SATA_ASID,
    mc::SMMU_VI_ASID,
    mc::SMMU_VIC_ASID,
    mc::SMMU_XUSB_HOST_ASID,
    mc::SMMU_XUSB_DEV_ASID,
    mc::SMMU_TSEC_ASID,
    mc::LATENCY_ALLOWANCE_AVPC_0,
    mc::LATENCY_ALLOWANCE_DC_0,
    mc::LATENCY_ALLOWANCE_DC_1,
    mc::LATENCY_ALLOWANCE_DCB_0,
    mc::LATENCY_ALLOWANCE_DCB_1,
    mc::LATENCY_ALLOWANCE_HC_0,
    mc::LATENCY_ALLOWANCE_HC_1,
    mc::LATENCY_ALLOWANCE_MPCORE_0,
    mc::LATENCY_ALLOWANCE_NVENC_0,
    mc::LATENCY_ALLOWANCE_PPCS_0,
    mc::LATENCY_ALLOWANCE_PPCS_1,
    mc::LATENCY_ALLOWANCE_ISP2_0,
    mc::LATENCY_ALLOWANCE_ISP2_1,
    mc::LATENCY_ALLOWANCE_XUSB_0,
    mc::LATENCY_ALLOWANCE_XUSB_1,
    mc::LATENCY_ALLOWANCE_TSEC_0,
    mc::LATENCY_ALLOWANCE_VIC_0,
    mc::LATENCY_ALLOWANCE_VI2_0,
    mc::LATENCY_ALLOWANCE_GPU_0,
    mc::LATENCY_ALLOWANCE_SDMMCA_0,
    mc::LATENCY_ALLOWANCE_SDMMCAA_0,
    mc::LATENCY_ALLOWANCE_SDMMC_0,
    mc::LATENCY_ALLOWANCE_SDMMCAB_0,
    mc::LATENCY_ALLOWANCE_NVDEC_0,
    mc::LATENCY_ALLOWANCE_GPU2_0,
    mc::DIS_PTSA_RATE,
    mc::DIS_PTSA_MIN,
    mc::DIS_PTSA_MAX,
    mc::DISB_PTSA_RATE,
    mc::DISB_PTSA_MIN,
    mc::DISB_PTSA_MAX,
    mc::VE_PTSA_RATE,
    mc::VE_PTSA_MIN,
    mc::VE_PTSA_MAX,
    mc::MLL_MPCORER_PTSA_RATE,
    mc::RING1_PTSA_RATE,
    mc::RING1_PTSA_MIN,
    mc::RING1_PTSA_MAX,
    mc::PCX_PTSA_RATE,
    mc::PCX_PTSA_MIN,
    mc::PCX_PTSA_MAX,
    mc::MSE_PTSA_RATE,
    mc::MSE_PTSA_MIN,
    mc::MSE_PTSA_MAX,
    mc::AHB_PTSA_RATE,
    mc::AHB_PTSA_MIN,
    mc::AHB_PTSA_MAX,
    mc::APB_PTSA_RATE,
    mc::APB_PTSA_MIN,
    mc::APB_PTSA_MAX,
    mc::FTOP_PTSA_RATE,
    mc::HOST_PTSA_RATE,
    mc::HOST_PTSA_MIN,
    mc::HOST_PTSA_MAX,
    mc::USBX_PTSA_RATE,
    mc::USBX_PTSA_MIN,
    mc::USBX_PTSA_MAX,
    mc::USBD_PTSA_RATE,
    mc::USBD_PTSA_MIN,
    mc::USBD_PTSA_MAX,
    mc::GK_PTSA_RATE,
    mc::GK_PTSA_MIN,
    mc::GK_PTSA_MAX,
    mc::AUD_PTSA_RATE,
    mc::AUD_PTSA_MIN,
    mc::AUD_PTSA_MAX,
    mc::VICPC_PTSA_RATE,
    mc::VICPC_PTSA_MIN,
    mc::VICPC_PTSA_MAX,
    mc::JPG_PTSA_RATE,
    mc::JPG_PTSA_MIN,
    mc::JPG_PTSA_MAX,
    mc::GK2_PTSA_RATE,
    mc::GK2_PTSA_MIN,
    mc::GK2_PTSA_MAX,
    mc::SDM_PTSA_RATE,
    mc::SDM_PTSA_MIN,
    mc::SDM_PTSA_MAX,
    mc::HDAPC_PTSA_RATE,
    mc::HDAPC_PTSA_MIN,
    mc::HDAPC_PTSA_MAX,
    mc::SEC_CARVEOUT_BOM,
    mc::SEC_CARVEOUT_SIZE_MB,
    mc::SCALED_LATENCY_ALLOWANCE_DISPLAY0A,
    mc::SCALED_LATENCY_ALLOWANCE_DISPLAY0AB,
    mc::SCALED_LATENCY_ALLOWANCE_DISPLAY0B,
    mc::SCALED_LATENCY_ALLOWANCE_DISPLAY0BB,
    mc::SCALED_LATENCY_ALLOWANCE_DISPLAY0C,
    mc::SCALED_LATENCY_ALLOWANCE_DISPLAY0CB,
    mc::EMEM_ARB_TIMING_RFCPB,
    mc::EMEM_ARB_TIMING_CCDMW,
    mc::EMEM_ARB_REFPB_HP_CTRL,
    mc::EMEM_ARB_REFPB_BANK_CTRL,
    mc::PTSA_GRANT_DECREMENT,
    mc::CLIENT_HOTRESET_CTRL_1,
    mc::CLIENT_HOTRESET_STATUS_1,
    mc::SMMU_PTC_FLUSH_1,
    mc::SMMU_DC1_ASID,
    mc::SMMU_SDMMC1A_ASID,
    mc::SMMU_SDMMC2A_ASID,
    mc::SMMU_SDMMC3A_ASID,
    mc::SMMU_SDMMC4A_ASID,
    mc::SMMU_ISP2B_ASID,
    mc::SMMU_GPU_ASID,
    mc::SMMU_GPUB_ASID,
    mc::SMMU_PPCS2_ASID,
    mc::SMMU_NVDEC_ASID,
    mc::SMMU_APE_ASID,
    mc::SMMU_SE_ASID,
    mc::SMMU_NVJPG_ASID,
    mc::SMMU_HC1_ASID,
    mc::SMMU_SE1_ASID,
    mc::SMMU_AXIAP_ASID,
    mc::SMMU_ETR_ASID,
    mc::SMMU_TSECB_ASID,
    mc::SMMU_TSEC1_ASID,
    mc::SMMU_TSECB1_ASID,
    mc::SMMU_NVDEC1_ASID,
    mc::EMEM_ARB_DHYST_CTRL,
    mc::EMEM_ARB_DHYST_TIMEOUT_UTIL_0,
    mc::EMEM_ARB_DHYST_TIMEOUT_UTIL_1,
    mc::EMEM_ARB_DHYST_TIMEOUT_UTIL_2,
    mc::EMEM_ARB_DHYST_TIMEOUT_UTIL_3,
    mc::EMEM_ARB_DHYST_TIMEOUT_UTIL_4,
    mc::EMEM_ARB_DHYST_TIMEOUT_UTIL_5,
    mc::EMEM_ARB_DHYST_TIMEOUT_UTIL_6,
    mc::EMEM_ARB_DHYST_TIMEOUT_UTIL_7,
    mc::ERR_GENERALIZED_CARVEOUT_STATUS,
    mc::SECURITY_CARVEOUT2_BOM,
    mc::SECURITY_CARVEOUT3_BOM,
]);

#[rustfmt::skip]
#[doc(alias = "Mc01AccessTable")]
static MC01_REGISTERS: AccessTable = AccessTable::new(&[
    mc::STAT_CONTROL,
    mc::STAT_EMC_CLOCK_LIMIT,
    mc::STAT_EMC_CLOCK_LIMIT_MSBS,
    mc::STAT_EMC_FILTER_SET0_ADR_LIMIT_LO,
    mc::STAT_EMC_FILTER_SET0_ADR_LIMIT_HI,
    mc::STAT_EMC_FILTER_SET0_SPARE,
    mc::STAT_EMC_FILTER_SET0_CLIENT_0,
    mc::STAT_EMC_FILTER_SET0_CLIENT_1,
    mc::STAT_EMC_FILTER_SET0_CLIENT_2,
    mc::STAT_EMC_FILTER_SET0_CLIENT_3,
    mc::STAT_EMC_SET0_COUNT,
    mc::STAT_EMC_SET0_COUNT_MSBS,
    mc::STAT_EMC_FILTER_SET1_ADR_LIMIT_LO,
    mc::STAT_EMC_FILTER_SET1_ADR_LIMIT_HI,
    mc::STAT_EMC_FILTER_SET1_SPARE,
    mc::STAT_EMC_FILTER_SET1_CLIENT_0,
    mc::STAT_EMC_FILTER_SET1_CLIENT_1,
    mc::STAT_EMC_FILTER_SET1_CLIENT_2,
    mc::STAT_EMC_FILTER_SET1_CLIENT_3,
    mc::STAT_EMC_SET1_COUNT,
    mc::STAT_EMC_SET1_COUNT_MSBS,
    mc::STAT_EMC_FILTER_SET0_ADR_LIMIT_UPPER,
    mc::STAT_EMC_FILTER_SET1_ADR_LIMIT_UPPER,
    mc::STAT_EMC_FILTER_SET0_CLIENT_4,
    mc::STAT_EMC_FILTER_SET1_CLIENT_4,
    mc::STAT_EMC_FILTER_SET0_CLIENT_5,
    mc::STAT_EMC_FILTER_SET1_CLIENT_5,
]);

/// Changes the bits of a register that are in `mask`, and returns its old
/// value. That is zero if the call replaces all bits.
fn access<B: Block>(registers: &impl Registers<B>, offset: usize, mask: u32, value: u32) -> u32 {
    let register = Register::new(offset);
    let old = match mask {
        u32::MAX => 0,
        _ => registers.read(register),
    };
    if mask != 0 {
        registers.write(register, old & !mask | value & mask);
    }
    old
}

impl<P: Platform> Monitor<P> {
    pub(super) fn read_write_register(
        &mut self,
        arguments: &mut Arguments,
    ) -> Result<(), CallError> {
        let [_, address, mask, value, ..] = arguments.0;
        let (mask, value) = (mask as u32, value as u32);
        ensure(is_aligned_u64(address, 4), CallError::InvalidArgument)?;

        let devices = &self.devices;
        let mc_start = PHYSICAL_DEVICE_MEMORY_CONTROLLER.start();
        let old = if let Some(offset) = PMC_REGISTERS.find(&PHYSICAL_DEVICE_PMC, address) {
            access(devices.power.registers(), offset, mask, value)
        } else if let Some(offset) = MC_REGISTERS.find(&PHYSICAL_DEVICE_MEMORY_CONTROLLER, address)
        {
            access(&devices.memory_controller, offset, mask, value)
        } else if let Some(offset) =
            MC01_REGISTERS.find(&PHYSICAL_DEVICE_MEMORY_CONTROLLER0, address)
        {
            access(&devices.memory_controller0, offset, mask, value)
        } else if let Some(offset) =
            MC01_REGISTERS.find(&PHYSICAL_DEVICE_MEMORY_CONTROLLER1, address)
        {
            access(&devices.memory_controller1, offset, mask, value)
        } else if let Some(register) = [mc::SMMU_AVPC_ASID, mc::SMMU_PPCS1_ASID]
            .into_iter()
            .find(|register| address == mc_start + register.offset() as u64)
        {
            // Nintendo pretends that access to the address spaces of the boot
            // processor and its DMA controller works. Only the first system
            // could really do it.
            if self.target_firmware() >= TargetFirmware::V2_0_0 {
                return Ok(());
            }
            access(&devices.memory_controller, register.offset(), mask, value)
        } else {
            return Err(CallError::InvalidArgument);
        };
        arguments.0[1] = old.into();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_soc::fuse::HardwareType;

    use super::*;
    use crate::testing::{Setup, saved_events};

    fn call(setup: &mut Setup, address: u64, mask: u64, value: u64) -> (u64, u64) {
        let mut arguments = Arguments([0xC300_0008, address, mask, value, 0, 0, 0, 0]);
        assert_eq!(setup.monitor.handle_call(1, &mut arguments), None);
        (arguments.0[0], arguments.0[1])
    }

    #[test]
    fn reads_and_writes() {
        let mut setup = Setup::erista();
        setup.pmc.preset(pmc::WAKE_MASK, 0x1234_5678);
        let address = 0x7000_E400 + 0xC;
        assert_eq!(call(&mut setup, address, 0, 0xFFFF), (0, 0x1234_5678));
        assert_eq!(call(&mut setup, address, 0xFF, 0xABCD), (0, 0x1234_5678));
        assert_eq!(setup.pmc.peek(pmc::WAKE_MASK), 0x1234_56CD);
        let all = u32::MAX.into();
        assert_eq!(call(&mut setup, address, all, 0x9_0000_0001), (0, 0));
        assert_eq!(setup.pmc.peek(pmc::WAKE_MASK), 1);
    }

    #[test]
    fn knows_all_blocks() {
        let mut setup = Setup::erista();
        saved_events(&setup.bus);
        for address in [0x7001_9010, 0x7001_CBC8, 0x7001_D100] {
            assert_eq!(call(&mut setup, address, 0xFFFF_FFFF, 5), (0, 0));
        }
        let expected = [("mc", 0x10, 5), ("mc0", 0xBC8, 5), ("mc1", 0x100, 5)];
        assert_eq!(saved_events(&setup.bus), expected);
    }

    #[test]
    fn refuses_other_registers() {
        let mut setup = Setup::erista();
        saved_events(&setup.bus);
        for address in [
            0x7000_E401,
            0x7000_E404,
            // Secure and normal scratch registers.
            0x7000_E4B0,
            0x7000_E450,
            0x7000_E3FC,
            // Carveouts of the memory controller.
            0x7001_9C08,
            0x7001_C000,
            0x7001_A010,
            0x1_7001_9010,
            0,
            u64::MAX - 3,
        ] {
            assert_eq!(call(&mut setup, address, 0xFFFF_FFFF, 5), (2, address));
        }
        assert_eq!(saved_events(&setup.bus), []);
    }

    #[test]
    fn pretends_to_change_the_boot_processors_memory() {
        let address = 0x7001_9000 + 0x23C;
        assert_eq!(mc::SMMU_AVPC_ASID.offset(), 0x23C);
        let mut setup = Setup::erista();
        saved_events(&setup.bus);
        assert_eq!(call(&mut setup, address, 0xFFFF_FFFF, 5), (0, address));
        assert_eq!(saved_events(&setup.bus), []);

        let mut setup = Setup::new(HardwareType::Icosa, TargetFirmware::V1_0_0);
        assert_eq!(call(&mut setup, address, 0xFFFF_FFFF, 5), (0, 0));
        assert_eq!(setup.memory_controller.peek(mc::SMMU_AVPC_ASID), 5);
    }
}
