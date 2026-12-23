// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory keeps its content without the memory controller.

use ams_exo_soc::fuse::SocType;
use ams_reg::{Register, Registers};
use ams_tegra::emc::{
    self, AdrCfgEmemNumdev, CfgDramAcpd, DeviceSelect, EmcStatusDramInSelfRefresh,
    EmcStatusNoOutstandingTransactions, EmcStatusTimingUpdateStalled, FbioCfg5DramType, MrwCnt,
};
use ams_tegra::pmc::{self, IoDpdCode, Pmc};
use ams_tegra::{State, Switch};
use ams_util::Timer;

use crate::{Devices, Platform, spin, wait_for};

impl<P: Platform> Devices<P> {
    /// Puts the frequency set point where the boot ROM looks for the values of
    /// the mode registers 3, 12 and 13.
    #[doc(alias = "SaveEmcFsp")]
    pub(crate) fn save_frequency_set_point(&self) {
        const SHIFT: u32 = 6;
        const MASK: u32 = 0b11 << SHIFT;
        let is_lpddr4 = self.emc.has(
            emc::FBIO_CFG5,
            emc::FBIO_CFG5_DRAM_TYPE.value(FbioCfg5DramType::Lpddr4),
        );
        assert!(is_lpddr4);

        let set_point: u32 = self.emc.read(emc::MRW3) & MASK;
        let store = |register: Register<Pmc>, mask: u32, value: u32| {
            let other: u32 = self.power.read(register) & !mask;
            self.power.write(register, other | value);
        };
        store(pmc::SCRATCH18, MASK, set_point);
        for register in [pmc::SCRATCH12, pmc::SCRATCH13] {
            store(register, MASK | MASK << 8, set_point | set_point << 8);
        }
    }

    #[doc(alias = "UpdateEmcTiming")]
    fn update_timing(&self) {
        self.emc.write_fields(
            emc::TIMING_CONTROL,
            emc::TIMING_CONTROL_TIMING_UPDATE.value(State::Enabled),
        );
        wait_for(
            &self.emc,
            emc::EMC_STATUS,
            emc::EMC_STATUS_TIMING_UPDATE_STALLED.value(EmcStatusTimingUpdateStalled::Done),
        );
    }

    fn has_two_devices(&self) -> bool {
        self.emc.has(
            emc::ADR_CFG,
            emc::ADR_CFG_EMEM_NUMDEV.value(AdrCfgEmemNumdev::N2),
        )
    }

    /// Stops all accesses to the memory and lets it refresh itself.
    #[doc(alias = "EnableSdramSelfRefresh")]
    pub(crate) fn enable_self_refresh(&self) {
        let is_dual_channel = self.emc.has(
            emc::FBIO_CFG7,
            emc::FBIO_CFG7_CH1_ENABLE.value(Switch::Enable),
        );
        assert!(is_dual_channel);

        self.emc.write_fields(
            emc::CFG,
            emc::CFG_DYN_SELF_REF.value(State::Disabled)
                | emc::CFG_DRAM_ACPD.value(CfgDramAcpd::NoPowerdown),
        );
        self.update_timing();
        self.timer.wait_us(5);

        self.emc.write(emc::ZCAL_INTERVAL, 0);
        self.emc.write_fields(
            emc::AUTO_CAL_CONFIG,
            emc::AUTO_CAL_CONFIG_AUTO_CAL_MEASURE_STALL.value(Switch::Enable)
                | emc::AUTO_CAL_CONFIG_AUTO_CAL_UPDATE_STALL.value(Switch::Enable)
                | emc::AUTO_CAL_CONFIG_AUTO_CAL_START.value(Switch::Disable),
        );

        let dll_disabled = emc::CFG_DIG_DLL_CFG_DLL_EN.value(State::Disabled);
        let has_dll = !self.emc.has(emc::CFG_DIG_DLL, dll_disabled);
        if has_dll {
            self.emc.modify(emc::CFG_DIG_DLL, dll_disabled);
        }
        self.update_timing();
        if has_dll {
            for channel in &self.emc_channels {
                wait_for(channel, emc::CFG_DIG_DLL, dll_disabled);
            }
        }

        self.emc.write_fields(
            emc::REQ_CTRL,
            emc::REQ_CTRL_STALL_ALL_READS.value(1) | emc::REQ_CTRL_STALL_ALL_WRITES.value(1),
        );
        for channel in &self.emc_channels {
            wait_for(
                channel,
                emc::EMC_STATUS,
                emc::EMC_STATUS_NO_OUTSTANDING_TRANSACTIONS
                    .value(EmcStatusNoOutstandingTransactions::Completed),
            );
        }

        self.emc.write_fields(
            emc::SELF_REF,
            emc::SELF_REF_SREF_DEV_SELECTN.value(DeviceSelect::Both)
                | emc::SELF_REF_SELF_REF_CMD.value(State::Enabled),
        );
        let refreshes_itself = match self.has_two_devices() {
            true => {
                emc::EMC_STATUS_DRAM_IN_SELF_REFRESH.value(EmcStatusDramInSelfRefresh::BothEnabled)
            }
            false => emc::EMC_STATUS_DRAM_DEV0_IN_SELF_REFRESH.value(State::Enabled),
        };
        // Nintendo's firmware reads the registers only once, which is a bug.
        for channel in &self.emc_channels {
            wait_for(channel, emc::EMC_STATUS, refreshes_itself);
        }
    }

    #[doc(alias = "EnableEmcAllSegmentsRefresh")]
    pub(crate) fn enable_refresh_of_all_segments(&self) {
        const PASR_SEGMENTS: u32 = 17;
        let write = |device: DeviceSelect| {
            self.emc.write_fields(
                emc::MRW,
                emc::MRW_DEV_SELECTN.value(device)
                    | emc::MRW_CNT.value(MrwCnt::Ext1)
                    | emc::MRW_MA.value(PASR_SEGMENTS)
                    | emc::MRW_OP.value(0),
            );
        };
        write(DeviceSelect::Dev0);
        if self.has_two_devices() {
            write(DeviceSelect::Dev1);
        }
    }

    #[doc(alias = "EnableDdrDeepPowerDown")]
    pub(crate) fn power_down_memory_pads(&self) {
        // The boot loader has stored the values there.
        let settings: u32 = self.emc.read(emc::PMC_SCRATCH3);
        self.power.write(
            pmc::DDR_CNTRL,
            settings & emc::PMC_SCRATCH3_DDR_CNTRL.mask(),
        );
        if settings & emc::PMC_SCRATCH3_WEAK_BIAS.mask() != 0 {
            const VTT_E_WB_ALL: u32 = 0x7FFF_0000;
            self.power.write(pmc::WEAK_BIAS, VTT_E_WB_ALL);
        }

        let pads3 = match self.fuses.soc_type() {
            SocType::Erista => 0x0FFF_FFFF,
            _ => 0x0FFF_9FFF,
        };
        self.power_down_pads(pmc::IO_DPD3_REQ, pmc::IO_DPD3_STATUS, pads3);
        self.power_down_pads(pmc::IO_DPD4_REQ, pmc::IO_DPD4_STATUS, 0x0FFF_1FFF);
    }

    #[doc(alias = "RequestAllPadsPowerDown")]
    fn power_down_pads(&self, request: Register<Pmc>, status: Register<Pmc>, expected: u32) {
        self.power.write(
            request,
            pmc::IO_DPD_REQ_CODE.value(IoDpdCode::DpdOn).bits() | 0x0FFF_FFFF,
        );
        while self.power.read(status) != expected {}
        spin(0x20);
    }
}
