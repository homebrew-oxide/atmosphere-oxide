// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The parts of a timing that go to registers as a group.

use ams_reg::Register;
use ams_tegra::emc::{self, Emc};
use ams_tegra::mc;
use bytemuck::{Pod, Zeroable};

/// Declares a struct with a value for each of the given registers. The order is
/// the one of the tables, and the one in which the registers are written.
macro_rules! register_values {
    (
        $(#[$meta:meta])*
        pub struct $name:ident: $module:ident::$block:ident [$count:literal] {
            $($field:ident = $register:ident,)*
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        #[repr(C)]
        #[allow(dead_code, reason = "most of them are only used as a group")]
        pub(crate) struct $name {
            $(pub(crate) $field: u32,)*
        }

        impl $name {
            pub(crate) fn iter(
                &self,
            ) -> impl Iterator<Item = (ams_reg::Register<$module::$block>, u32)> {
                static REGISTERS: [ams_reg::Register<$module::$block>; $count] =
                    [$($module::$register),*];
                let values: &[u32] = bytemuck::cast_slice(core::slice::from_ref(self));
                REGISTERS.iter().copied().zip(values.iter().copied())
            }
        }
    };
}
pub(crate) use register_values;

register_values! {
    /// The timing of the arbiter.
    #[doc(alias = "FOREACH_BURST_MC_REG")]
    pub struct Arbiter: mc::Mc [33] {
        emem_arb_cfg = EMEM_ARB_CFG,
        emem_arb_outstanding_req = EMEM_ARB_OUTSTANDING_REQ,
        emem_arb_refpb_hp_ctrl = EMEM_ARB_REFPB_HP_CTRL,
        emem_arb_refpb_bank_ctrl = EMEM_ARB_REFPB_BANK_CTRL,
        emem_arb_timing_rcd = EMEM_ARB_TIMING_RCD,
        emem_arb_timing_rp = EMEM_ARB_TIMING_RP,
        emem_arb_timing_rc = EMEM_ARB_TIMING_RC,
        emem_arb_timing_ras = EMEM_ARB_TIMING_RAS,
        emem_arb_timing_faw = EMEM_ARB_TIMING_FAW,
        emem_arb_timing_rrd = EMEM_ARB_TIMING_RRD,
        emem_arb_timing_rap2pre = EMEM_ARB_TIMING_RAP2PRE,
        emem_arb_timing_wap2pre = EMEM_ARB_TIMING_WAP2PRE,
        emem_arb_timing_r2r = EMEM_ARB_TIMING_R2R,
        emem_arb_timing_w2w = EMEM_ARB_TIMING_W2W,
        emem_arb_timing_r2w = EMEM_ARB_TIMING_R2W,
        emem_arb_timing_ccdmw = EMEM_ARB_TIMING_CCDMW,
        emem_arb_timing_w2r = EMEM_ARB_TIMING_W2R,
        emem_arb_timing_rfcpb = EMEM_ARB_TIMING_RFCPB,
        emem_arb_da_turns = EMEM_ARB_DA_TURNS,
        emem_arb_da_covers = EMEM_ARB_DA_COVERS,
        emem_arb_misc0 = EMEM_ARB_MISC0,
        emem_arb_misc1 = EMEM_ARB_MISC1,
        emem_arb_misc2 = EMEM_ARB_MISC2,
        emem_arb_ring1_throttle = EMEM_ARB_RING1_THROTTLE,
        emem_arb_dhyst_ctrl = EMEM_ARB_DHYST_CTRL,
        emem_arb_dhyst_timeout_util_0 = EMEM_ARB_DHYST_TIMEOUT_UTIL_0,
        emem_arb_dhyst_timeout_util_1 = EMEM_ARB_DHYST_TIMEOUT_UTIL_1,
        emem_arb_dhyst_timeout_util_2 = EMEM_ARB_DHYST_TIMEOUT_UTIL_2,
        emem_arb_dhyst_timeout_util_3 = EMEM_ARB_DHYST_TIMEOUT_UTIL_3,
        emem_arb_dhyst_timeout_util_4 = EMEM_ARB_DHYST_TIMEOUT_UTIL_4,
        emem_arb_dhyst_timeout_util_5 = EMEM_ARB_DHYST_TIMEOUT_UTIL_5,
        emem_arb_dhyst_timeout_util_6 = EMEM_ARB_DHYST_TIMEOUT_UTIL_6,
        emem_arb_dhyst_timeout_util_7 = EMEM_ARB_DHYST_TIMEOUT_UTIL_7,
    }
}

register_values! {
    /// How long the devices can wait for the memory.
    #[doc(alias = "FOREACH_LA_SCALE_REG")]
    pub struct LatencyAllowance: mc::Mc [24] {
        mll_mpcorer_ptsa_rate = MLL_MPCORER_PTSA_RATE,
        ftop_ptsa_rate = FTOP_PTSA_RATE,
        ptsa_grant_decrement = PTSA_GRANT_DECREMENT,
        latency_allowance_xusb_0 = LATENCY_ALLOWANCE_XUSB_0,
        latency_allowance_xusb_1 = LATENCY_ALLOWANCE_XUSB_1,
        latency_allowance_tsec_0 = LATENCY_ALLOWANCE_TSEC_0,
        latency_allowance_sdmmca_0 = LATENCY_ALLOWANCE_SDMMCA_0,
        latency_allowance_sdmmcaa_0 = LATENCY_ALLOWANCE_SDMMCAA_0,
        latency_allowance_sdmmc_0 = LATENCY_ALLOWANCE_SDMMC_0,
        latency_allowance_sdmmcab_0 = LATENCY_ALLOWANCE_SDMMCAB_0,
        latency_allowance_ppcs_0 = LATENCY_ALLOWANCE_PPCS_0,
        latency_allowance_ppcs_1 = LATENCY_ALLOWANCE_PPCS_1,
        latency_allowance_mpcore_0 = LATENCY_ALLOWANCE_MPCORE_0,
        latency_allowance_hc_0 = LATENCY_ALLOWANCE_HC_0,
        latency_allowance_hc_1 = LATENCY_ALLOWANCE_HC_1,
        latency_allowance_avpc_0 = LATENCY_ALLOWANCE_AVPC_0,
        latency_allowance_gpu_0 = LATENCY_ALLOWANCE_GPU_0,
        latency_allowance_gpu2_0 = LATENCY_ALLOWANCE_GPU2_0,
        latency_allowance_nvenc_0 = LATENCY_ALLOWANCE_NVENC_0,
        latency_allowance_nvdec_0 = LATENCY_ALLOWANCE_NVDEC_0,
        latency_allowance_vic_0 = LATENCY_ALLOWANCE_VIC_0,
        latency_allowance_vi2_0 = LATENCY_ALLOWANCE_VI2_0,
        latency_allowance_isp2_0 = LATENCY_ALLOWANCE_ISP2_0,
        latency_allowance_isp2_1 = LATENCY_ALLOWANCE_ISP2_1,
    }
}

/// Mode registers of the memory that the training of one channel changes. The
/// indices are the mode register from `MRW10` on, and the channel.
#[doc(alias = "FOREACH_PER_CHANNEL_BURST_REG")]
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct ChannelBurst(pub(crate) [[u32; 2]; 4]);

/// Settings for the reference voltage, by rank and channel.
#[doc(alias = "FOREACH_PER_CHANNEL_VREF_REG")]
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct ChannelVref([[u32; 2]; 2]);

/// Offsets for the results of the training, by byte and channel.
#[doc(alias = "FOREACH_PER_CHANNEL_TRAINING_MOD_REG")]
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct ChannelTraining([[u32; 2]; 10]);

/// Delays in full clocks, by rank and channel.
#[doc(alias = "FOREACH_PER_CHANNEL_TRIM_REG")]
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct ChannelTrims {
    pub(crate) command: [u32; 2],
    /// Three bits for each byte.
    pub(crate) data: [[u32; 2]; 2],
    pub(crate) quse: [[u32; 2]; 2],
}

impl ChannelTrims {
    pub(crate) const COMMAND: [Register<Emc>; 2] = [emc::CMD_BRLSHFT_0, emc::CMD_BRLSHFT_1];
    pub(crate) const DATA: [Register<Emc>; 2] = [emc::DATA_BRLSHFT_0, emc::DATA_BRLSHFT_1];
    pub(crate) const QUSE: [[Register<Emc>; 2]; 2] = [
        [emc::QUSE_BRLSHFT_0, emc::QUSE_BRLSHFT_1],
        [emc::QUSE_BRLSHFT_2, emc::QUSE_BRLSHFT_3],
    ];
}

/// Calls `write` with the channel, the register and the value for everything
/// that differs between the channels.
pub(crate) trait ChannelValues {
    fn for_each(&self, write: impl FnMut(usize, Register<Emc>, u32));
}

/// Writes one register in both channels.
fn both(
    register: Register<Emc>,
    values: [u32; 2],
    write: &mut impl FnMut(usize, Register<Emc>, u32),
) {
    write(0, register, values[0]);
    write(1, register, values[1]);
}

impl ChannelValues for ChannelBurst {
    fn for_each(&self, mut write: impl FnMut(usize, Register<Emc>, u32)) {
        let registers = [emc::MRW10, emc::MRW11, emc::MRW12, emc::MRW13];
        for (register, values) in registers.into_iter().zip(self.0) {
            both(register, values, &mut write);
        }
    }
}

impl ChannelValues for ChannelVref {
    fn for_each(&self, mut write: impl FnMut(usize, Register<Emc>, u32)) {
        both(emc::TRAINING_OPT_DQS_IB_VREF_RANK0, self.0[0], &mut write);
        both(emc::TRAINING_OPT_DQS_IB_VREF_RANK1, self.0[1], &mut write);
    }
}

impl ChannelValues for ChannelTraining {
    fn for_each(&self, mut write: impl FnMut(usize, Register<Emc>, u32)) {
        let registers = [
            emc::TRAINING_RW_OFFSET_IB_BYTE0,
            emc::TRAINING_RW_OFFSET_IB_BYTE1,
            emc::TRAINING_RW_OFFSET_IB_BYTE2,
            emc::TRAINING_RW_OFFSET_IB_BYTE3,
            emc::TRAINING_RW_OFFSET_IB_MISC,
            emc::TRAINING_RW_OFFSET_OB_BYTE0,
            emc::TRAINING_RW_OFFSET_OB_BYTE1,
            emc::TRAINING_RW_OFFSET_OB_BYTE2,
            emc::TRAINING_RW_OFFSET_OB_BYTE3,
            emc::TRAINING_RW_OFFSET_OB_MISC,
        ];
        for (register, values) in registers.into_iter().zip(self.0) {
            both(register, values, &mut write);
        }
    }
}

impl ChannelValues for ChannelTrims {
    fn for_each(&self, mut write: impl FnMut(usize, Register<Emc>, u32)) {
        write(0, Self::COMMAND[0], self.command[0]);
        write(1, Self::COMMAND[1], self.command[1]);
        both(Self::DATA[0], self.data[0], &mut write);
        both(Self::DATA[1], self.data[1], &mut write);
        for (registers, values) in Self::QUSE.into_iter().zip(self.quse) {
            write(0, registers[0], values[0]);
            write(1, registers[1], values[1]);
        }
    }
}

/// Three registers for each byte, with one delay for each of its nine lines.
pub(crate) type LineDelays = [u32; 3];

/// Delays in parts of a clock. `input` is what the SoC reads.
///
/// The indices of the arrays are the rank, then the byte or a pair of bytes. The
/// first half of the bytes belongs to the first channel.
#[doc(alias = "FOREACH_TRIM_REG")]
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct Trims {
    pub(crate) input_strobes: [[u32; 4]; 2],
    pub(crate) input_lines: [[LineDelays; 8]; 2],
    pub(crate) strobe_vref: [u32; 2],
    pub(crate) input_vref: [u32; 2],
    output_rank0: [u32; 4],
    pub(crate) command: [u32; 2],
    output_rank1: [u32; 4],
    output_lines_rank0: [LineDelays; 8],
    pub(crate) command_lines: [LineDelays; 4],
    output_lines_rank1: [LineDelays; 8],
    pub(crate) quse: [[u32; 4]; 2],
}

impl Trims {
    pub(crate) const INPUT_STROBES: Register<Emc> = emc::PMACRO_IB_DDLL_LONG_DQS_RANK0_0;
    pub(crate) const INPUT_LINES: Register<Emc> = emc::PMACRO_IB_DDLL_SHORT_DQ_RANK0_BYTE0_0;
    pub(crate) const OUTPUT: Register<Emc> = emc::PMACRO_OB_DDLL_LONG_DQ_RANK0_0;
    pub(crate) const OUTPUT_LINES: Register<Emc> = emc::PMACRO_OB_DDLL_SHORT_DQ_RANK0_BYTE0_0;
    pub(crate) const COMMAND_LINES: Register<Emc> = emc::PMACRO_OB_DDLL_SHORT_DQ_RANK0_CMD0_0;
    pub(crate) const QUSE: Register<Emc> = emc::PMACRO_QUSE_DDLL_RANK0_0;

    /// The register for a pair of bytes, where `first` is for the first pair of
    /// the first rank.
    pub(crate) const fn pair_register(
        first: Register<Emc>,
        rank: usize,
        pair: usize,
    ) -> Register<Emc> {
        first.add(0x20 * rank + 4 * pair)
    }

    /// One of the three registers for a byte, where `first` is the first one for
    /// the first byte of the first rank.
    pub(crate) const fn line_register(
        first: Register<Emc>,
        rank: usize,
        byte: usize,
        part: usize,
    ) -> Register<Emc> {
        first.add(0x100 * rank + 0x10 * byte + 4 * part)
    }

    pub(crate) fn output(&mut self, rank: usize) -> &mut [u32; 4] {
        [&mut self.output_rank0, &mut self.output_rank1][rank]
    }

    pub(crate) fn output_lines(&mut self, rank: usize) -> &mut [LineDelays; 8] {
        [&mut self.output_lines_rank0, &mut self.output_lines_rank1][rank]
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (Register<Emc>, u32)> {
        let pairs =
            |first, rank, count| (0..count).map(move |pair| Self::pair_register(first, rank, pair));
        let lines = |first, rank, bytes: usize| {
            (0..bytes * 3).map(move |index| Self::line_register(first, rank, index / 3, index % 3))
        };
        let registers = pairs(Self::INPUT_STROBES, 0, 4)
            .chain(pairs(Self::INPUT_STROBES, 1, 4))
            .chain(lines(Self::INPUT_LINES, 0, 8))
            .chain(lines(Self::INPUT_LINES, 1, 8))
            .chain([emc::PMACRO_IB_VREF_DQS_0, emc::PMACRO_IB_VREF_DQS_1])
            .chain([emc::PMACRO_IB_VREF_DQ_0, emc::PMACRO_IB_VREF_DQ_1])
            // The delays of the commands follow the ones of the first rank.
            .chain(pairs(Self::OUTPUT, 0, 6))
            .chain(pairs(Self::OUTPUT, 1, 4))
            .chain(lines(Self::OUTPUT_LINES, 0, 12))
            .chain(lines(Self::OUTPUT_LINES, 1, 8))
            .chain(pairs(Self::QUSE, 0, 4))
            .chain(pairs(Self::QUSE, 1, 4));
        let values: &[u32] = bytemuck::cast_slice(core::slice::from_ref(self));
        registers.zip(values.iter().copied())
    }
}
