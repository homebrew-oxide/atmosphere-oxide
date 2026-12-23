// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_tegra::emc;
use bytemuck::{Pod, Zeroable};

use crate::clock_tree::{Averages, ClockTree, Delays, Oscillators};
use crate::controller::{Clock, Results};
use crate::registers::{
    Arbiter, ChannelBurst, ChannelTraining, ChannelTrims, ChannelVref, LatencyAllowance, Trims,
    register_values,
};
use crate::training::Training;

/// All settings for one speed of the memory.
#[doc(alias = "EmcDvfsTimingTable")]
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
#[allow(dead_code, reason = "the layout is the one of the tables")]
pub(crate) struct Timing {
    revision: u32,
    version: [u32; 15],
    pub(crate) rate_khz: u32,
    min_volt: u32,
    gpu_min_volt: u32,
    clock_source: [u32; 8],
    pub(crate) clk_src_emc: u32,
    pub(crate) needs_training: Training,
    pub(crate) training_pattern: u32,
    /// Not zero after the training.
    pub(crate) trained: u32,
    /// Not zero if the delays need changes while the memory runs.
    pub(crate) periodic_training: u32,
    pub(crate) trained_clock_tree: ClockTree,
    pub(crate) current_clock_tree: ClockTree,
    pub(crate) run_clocks: u32,
    pub(crate) tree_margin: u32,
    /// The numbers of registers in the groups below.
    pub(crate) counts: [u32; 9],
    pub(crate) averages: Averages,
    pub(crate) burst: Burst,
    pub(crate) burst_channels: ChannelBurst,
    pub(crate) shadow_command: Burst,
    pub(crate) shadow_quse: Burst,
    pub(crate) shadow_data: Burst,
    pub(crate) trims: Trims,
    pub(crate) trim_channels: ChannelTrims,
    pub(crate) vref_channels: ChannelVref,
    pub(crate) dram: DramTimings,
    pub(crate) training_channels: ChannelTraining,
    /// Corrections for the results of the training, by byte. Bit 31 is the sign.
    pub(crate) save_restore_mod_regs: [u32; 12],
    pub(crate) arbiter: Arbiter,
    pub(crate) latency_allowance: LatencyAllowance,
    pub(crate) min_mrs_wait: u32,
    pub(crate) emc_mrw: u32,
    pub(crate) emc_mrw2: u32,
    pub(crate) emc_mrw3: u32,
    pub(crate) emc_mrw4: u32,
    pub(crate) emc_mrw9: u32,
    pub(crate) emc_mrs: u32,
    pub(crate) emc_emrs: u32,
    pub(crate) emc_emrs2: u32,
    pub(crate) emc_auto_cal_config: u32,
    /// From `AUTO_CAL_CONFIG2` on.
    pub(crate) emc_auto_cal_configs: [u32; 7],
    pub(crate) emc_cfg_2: u32,
    pub(crate) emc_sel_dpd_ctrl: u32,
    pub(crate) emc_fdpd_ctrl_cmd_no_ramp: u32,
    pub(crate) dll_clk_src: u32,
    pub(crate) clk_out_enb_x_0_clk_enb_emc_dll: u32,
    pub(crate) latency: u32,
}

const _: () = assert!(size_of::<Timing>() == 0x1340);

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
#[allow(dead_code, reason = "the layout is the one of the tables")]
pub(crate) struct DramTimings {
    pub(crate) t_rp: u32,
    pub(crate) t_fc_lpddr4: u32,
    pub(crate) t_rfc: u32,
    pub(crate) t_pdex: u32,
    pub(crate) rl: u32,
}

impl Timing {
    pub(crate) fn clock(&self) -> Clock {
        Clock {
            rate_khz: self.rate_khz,
            source: self.clk_src_emc,
        }
    }

    /// Returns the length of a clock in picoseconds.
    pub(crate) fn period(&self) -> u32 {
        1_000_000_000 / self.rate_khz
    }

    pub(crate) fn oscillators(&self) -> Oscillators {
        Oscillators {
            rate_khz: self.rate_khz,
            run_clocks: self.run_clocks,
        }
    }

    pub(crate) fn delays(&mut self) -> Delays<'_> {
        Delays {
            averages: &mut self.averages,
            current: &mut self.current_clock_tree,
            trained: &mut self.trained_clock_tree,
            rate_khz: self.rate_khz,
            tree_margin: self.tree_margin,
        }
    }

    pub(crate) fn results(&mut self) -> Results<'_> {
        Results {
            trims: &mut self.trims,
            trim_channels: &mut self.trim_channels,
            burst_channels: &mut self.burst_channels,
            corrections: &self.save_restore_mod_regs,
        }
    }

    /// Returns the settings for a training or for normal use.
    pub(crate) fn settings(&self, training: Training) -> &Burst {
        if training.has(Training::ANY_COMMAND) {
            &self.shadow_command
        } else if training.has(Training::ANY_QUSE) {
            &self.shadow_quse
        } else if training.has(Training::ANY_DATA) {
            &self.shadow_data
        } else {
            &self.burst
        }
    }
}

register_values! {
    /// The settings of the memory controller.
    #[doc(alias = "FOREACH_BURST_REG")]
    pub struct Burst: emc::Emc [221] {
        rc = RC,
        rfc = RFC,
        rfcpb = RFCPB,
        refctrl2 = REFCTRL2,
        rfc_slr = RFC_SLR,
        ras = RAS,
        rp = RP,
        r2w = R2W,
        w2r = W2R,
        r2p = R2P,
        w2p = W2P,
        r2r = R2R,
        tppd = TPPD,
        ccdmw = CCDMW,
        rd_rcd = RD_RCD,
        wr_rcd = WR_RCD,
        rrd = RRD,
        rext = REXT,
        wext = WEXT,
        wdv_chk = WDV_CHK,
        wdv = WDV,
        wsv = WSV,
        wev = WEV,
        wdv_mask = WDV_MASK,
        ws_duration = WS_DURATION,
        we_duration = WE_DURATION,
        quse = QUSE,
        quse_width = QUSE_WIDTH,
        ibdly = IBDLY,
        obdly = OBDLY,
        einput = EINPUT,
        mrw6 = MRW6,
        einput_duration = EINPUT_DURATION,
        puterm_extra = PUTERM_EXTRA,
        puterm_width = PUTERM_WIDTH,
        qrst = QRST,
        qsafe = QSAFE,
        rdv = RDV,
        rdv_mask = RDV_MASK,
        rdv_early = RDV_EARLY,
        rdv_early_mask = RDV_EARLY_MASK,
        refresh = REFRESH,
        burst_refresh_num = BURST_REFRESH_NUM,
        pre_refresh_req_cnt = PRE_REFRESH_REQ_CNT,
        pdex2wr = PDEX2WR,
        pdex2rd = PDEX2RD,
        pchg2pden = PCHG2PDEN,
        act2pden = ACT2PDEN,
        ar2pden = AR2PDEN,
        rw2pden = RW2PDEN,
        cke2pden = CKE2PDEN,
        pdex2cke = PDEX2CKE,
        pdex2mrr = PDEX2MRR,
        txsr = TXSR,
        txsrdll = TXSRDLL,
        tcke = TCKE,
        tckesr = TCKESR,
        tpd = TPD,
        tfaw = TFAW,
        trpab = TRPAB,
        tclkstable = TCLKSTABLE,
        tclkstop = TCLKSTOP,
        mrw7 = MRW7,
        trefbw = TREFBW,
        odt_write = ODT_WRITE,
        fbio_cfg5 = FBIO_CFG5,
        fbio_cfg7 = FBIO_CFG7,
        cfg_dig_dll = CFG_DIG_DLL,
        cfg_dig_dll_period = CFG_DIG_DLL_PERIOD,
        pmacro_ib_rxrt = PMACRO_IB_RXRT,
        cfg_pipe_1 = CFG_PIPE_1,
        cfg_pipe_2 = CFG_PIPE_2,
        pmacro_quse_ddll_rank0_4 = PMACRO_QUSE_DDLL_RANK0_4,
        pmacro_quse_ddll_rank0_5 = PMACRO_QUSE_DDLL_RANK0_5,
        pmacro_quse_ddll_rank1_4 = PMACRO_QUSE_DDLL_RANK1_4,
        pmacro_quse_ddll_rank1_5 = PMACRO_QUSE_DDLL_RANK1_5,
        mrw8 = MRW8,
        pmacro_ob_ddll_long_dq_rank1_4 = PMACRO_OB_DDLL_LONG_DQ_RANK1_4,
        pmacro_ob_ddll_long_dq_rank1_5 = PMACRO_OB_DDLL_LONG_DQ_RANK1_5,
        pmacro_ob_ddll_long_dqs_rank0_0 = PMACRO_OB_DDLL_LONG_DQS_RANK0_0,
        pmacro_ob_ddll_long_dqs_rank0_1 = PMACRO_OB_DDLL_LONG_DQS_RANK0_1,
        pmacro_ob_ddll_long_dqs_rank0_2 = PMACRO_OB_DDLL_LONG_DQS_RANK0_2,
        pmacro_ob_ddll_long_dqs_rank0_3 = PMACRO_OB_DDLL_LONG_DQS_RANK0_3,
        pmacro_ob_ddll_long_dqs_rank0_4 = PMACRO_OB_DDLL_LONG_DQS_RANK0_4,
        pmacro_ob_ddll_long_dqs_rank0_5 = PMACRO_OB_DDLL_LONG_DQS_RANK0_5,
        pmacro_ob_ddll_long_dqs_rank1_0 = PMACRO_OB_DDLL_LONG_DQS_RANK1_0,
        pmacro_ob_ddll_long_dqs_rank1_1 = PMACRO_OB_DDLL_LONG_DQS_RANK1_1,
        pmacro_ob_ddll_long_dqs_rank1_2 = PMACRO_OB_DDLL_LONG_DQS_RANK1_2,
        pmacro_ob_ddll_long_dqs_rank1_3 = PMACRO_OB_DDLL_LONG_DQS_RANK1_3,
        pmacro_ob_ddll_long_dqs_rank1_4 = PMACRO_OB_DDLL_LONG_DQS_RANK1_4,
        pmacro_ob_ddll_long_dqs_rank1_5 = PMACRO_OB_DDLL_LONG_DQS_RANK1_5,
        pmacro_ddll_long_cmd_0 = PMACRO_DDLL_LONG_CMD_0,
        pmacro_ddll_long_cmd_1 = PMACRO_DDLL_LONG_CMD_1,
        pmacro_ddll_long_cmd_2 = PMACRO_DDLL_LONG_CMD_2,
        pmacro_ddll_long_cmd_3 = PMACRO_DDLL_LONG_CMD_3,
        pmacro_ddll_long_cmd_4 = PMACRO_DDLL_LONG_CMD_4,
        pmacro_ddll_short_cmd_0 = PMACRO_DDLL_SHORT_CMD_0,
        pmacro_ddll_short_cmd_1 = PMACRO_DDLL_SHORT_CMD_1,
        pmacro_ddll_short_cmd_2 = PMACRO_DDLL_SHORT_CMD_2,
        pmacro_ob_ddll_short_dq_rank0_byte0_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_BYTE0_3,
        pmacro_ob_ddll_short_dq_rank0_byte1_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_BYTE1_3,
        pmacro_ob_ddll_short_dq_rank0_byte2_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_BYTE2_3,
        pmacro_ob_ddll_short_dq_rank0_byte3_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_BYTE3_3,
        pmacro_ob_ddll_short_dq_rank0_byte4_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_BYTE4_3,
        pmacro_ob_ddll_short_dq_rank0_byte5_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_BYTE5_3,
        pmacro_ob_ddll_short_dq_rank0_byte6_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_BYTE6_3,
        pmacro_ob_ddll_short_dq_rank0_byte7_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_BYTE7_3,
        pmacro_ob_ddll_short_dq_rank0_cmd0_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_CMD0_3,
        pmacro_ob_ddll_short_dq_rank0_cmd1_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_CMD1_3,
        pmacro_ob_ddll_short_dq_rank0_cmd2_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_CMD2_3,
        pmacro_ob_ddll_short_dq_rank0_cmd3_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK0_CMD3_3,
        pmacro_ob_ddll_short_dq_rank1_byte0_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_BYTE0_3,
        pmacro_ob_ddll_short_dq_rank1_byte1_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_BYTE1_3,
        pmacro_ob_ddll_short_dq_rank1_byte2_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_BYTE2_3,
        pmacro_ob_ddll_short_dq_rank1_byte3_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_BYTE3_3,
        pmacro_ob_ddll_short_dq_rank1_byte4_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_BYTE4_3,
        pmacro_ob_ddll_short_dq_rank1_byte5_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_BYTE5_3,
        pmacro_ob_ddll_short_dq_rank1_byte6_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_BYTE6_3,
        pmacro_ob_ddll_short_dq_rank1_byte7_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_BYTE7_3,
        pmacro_ob_ddll_short_dq_rank1_cmd0_0 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD0_0,
        pmacro_ob_ddll_short_dq_rank1_cmd0_1 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD0_1,
        pmacro_ob_ddll_short_dq_rank1_cmd0_2 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD0_2,
        pmacro_ob_ddll_short_dq_rank1_cmd0_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD0_3,
        pmacro_ob_ddll_short_dq_rank1_cmd1_0 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD1_0,
        pmacro_ob_ddll_short_dq_rank1_cmd1_1 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD1_1,
        pmacro_ob_ddll_short_dq_rank1_cmd1_2 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD1_2,
        pmacro_ob_ddll_short_dq_rank1_cmd1_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD1_3,
        pmacro_ob_ddll_short_dq_rank1_cmd2_0 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD2_0,
        pmacro_ob_ddll_short_dq_rank1_cmd2_1 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD2_1,
        pmacro_ob_ddll_short_dq_rank1_cmd2_2 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD2_2,
        pmacro_ob_ddll_short_dq_rank1_cmd2_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD2_3,
        pmacro_ob_ddll_short_dq_rank1_cmd3_0 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD3_0,
        pmacro_ob_ddll_short_dq_rank1_cmd3_1 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD3_1,
        pmacro_ob_ddll_short_dq_rank1_cmd3_2 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD3_2,
        pmacro_ob_ddll_short_dq_rank1_cmd3_3 = PMACRO_OB_DDLL_SHORT_DQ_RANK1_CMD3_3,
        txdsrvttgen = TXDSRVTTGEN,
        fdpd_ctrl_dq = FDPD_CTRL_DQ,
        fdpd_ctrl_cmd = FDPD_CTRL_CMD,
        fbio_spare = FBIO_SPARE,
        zcal_interval = ZCAL_INTERVAL,
        zcal_wait_cnt = ZCAL_WAIT_CNT,
        mrs_wait_cnt = MRS_WAIT_CNT,
        mrs_wait_cnt2 = MRS_WAIT_CNT2,
        auto_cal_channel = AUTO_CAL_CHANNEL,
        dll_cfg_0 = DLL_CFG_0,
        dll_cfg_1 = DLL_CFG_1,
        pmacro_autocal_cfg_common = PMACRO_AUTOCAL_CFG_COMMON,
        pmacro_zctrl = PMACRO_ZCTRL,
        cfg = CFG,
        cfg_pipe = CFG_PIPE,
        dyn_self_ref_control = DYN_SELF_REF_CONTROL,
        qpop = QPOP,
        dqs_brlshft_0 = DQS_BRLSHFT_0,
        dqs_brlshft_1 = DQS_BRLSHFT_1,
        cmd_brlshft_2 = CMD_BRLSHFT_2,
        cmd_brlshft_3 = CMD_BRLSHFT_3,
        pmacro_pad_cfg_ctrl = PMACRO_PAD_CFG_CTRL,
        pmacro_data_pad_rx_ctrl = PMACRO_DATA_PAD_RX_CTRL,
        pmacro_cmd_pad_rx_ctrl = PMACRO_CMD_PAD_RX_CTRL,
        pmacro_data_rx_term_mode = PMACRO_DATA_RX_TERM_MODE,
        pmacro_cmd_rx_term_mode = PMACRO_CMD_RX_TERM_MODE,
        pmacro_cmd_pad_tx_ctrl = PMACRO_CMD_PAD_TX_CTRL,
        pmacro_data_pad_tx_ctrl = PMACRO_DATA_PAD_TX_CTRL,
        pmacro_common_pad_tx_ctrl = PMACRO_COMMON_PAD_TX_CTRL,
        pmacro_vttgen_ctrl_0 = PMACRO_VTTGEN_CTRL_0,
        pmacro_vttgen_ctrl_1 = PMACRO_VTTGEN_CTRL_1,
        pmacro_vttgen_ctrl_2 = PMACRO_VTTGEN_CTRL_2,
        pmacro_brick_ctrl_rfu1 = PMACRO_BRICK_CTRL_RFU1,
        pmacro_cmd_brick_ctrl_fdpd = PMACRO_CMD_BRICK_CTRL_FDPD,
        pmacro_brick_ctrl_rfu2 = PMACRO_BRICK_CTRL_RFU2,
        pmacro_data_brick_ctrl_fdpd = PMACRO_DATA_BRICK_CTRL_FDPD,
        pmacro_bg_bias_ctrl_0 = PMACRO_BG_BIAS_CTRL_0,
        cfg_3 = CFG_3,
        pmacro_tx_pwrd_0 = PMACRO_TX_PWRD_0,
        pmacro_tx_pwrd_1 = PMACRO_TX_PWRD_1,
        pmacro_tx_pwrd_2 = PMACRO_TX_PWRD_2,
        pmacro_tx_pwrd_3 = PMACRO_TX_PWRD_3,
        pmacro_tx_pwrd_4 = PMACRO_TX_PWRD_4,
        pmacro_tx_pwrd_5 = PMACRO_TX_PWRD_5,
        config_sample_delay = CONFIG_SAMPLE_DELAY,
        pmacro_tx_sel_clk_src_0 = PMACRO_TX_SEL_CLK_SRC_0,
        pmacro_tx_sel_clk_src_1 = PMACRO_TX_SEL_CLK_SRC_1,
        pmacro_tx_sel_clk_src_2 = PMACRO_TX_SEL_CLK_SRC_2,
        pmacro_tx_sel_clk_src_3 = PMACRO_TX_SEL_CLK_SRC_3,
        pmacro_tx_sel_clk_src_4 = PMACRO_TX_SEL_CLK_SRC_4,
        pmacro_tx_sel_clk_src_5 = PMACRO_TX_SEL_CLK_SRC_5,
        pmacro_ddll_bypass = PMACRO_DDLL_BYPASS,
        pmacro_ddll_pwrd_0 = PMACRO_DDLL_PWRD_0,
        pmacro_ddll_pwrd_1 = PMACRO_DDLL_PWRD_1,
        pmacro_ddll_pwrd_2 = PMACRO_DDLL_PWRD_2,
        pmacro_cmd_ctrl_0 = PMACRO_CMD_CTRL_0,
        pmacro_cmd_ctrl_1 = PMACRO_CMD_CTRL_1,
        pmacro_cmd_ctrl_2 = PMACRO_CMD_CTRL_2,
        tr_timing_0 = TR_TIMING_0,
        tr_dvfs = TR_DVFS,
        tr_ctrl_1 = TR_CTRL_1,
        tr_rdv = TR_RDV,
        tr_qpop = TR_QPOP,
        tr_rdv_mask = TR_RDV_MASK,
        mrw14 = MRW14,
        tr_qsafe = TR_QSAFE,
        tr_qrst = TR_QRST,
        training_ctrl = TRAINING_CTRL,
        training_settle = TRAINING_SETTLE,
        training_vref_settle = TRAINING_VREF_SETTLE,
        training_ca_fine_ctrl = TRAINING_CA_FINE_CTRL,
        training_ca_ctrl_misc = TRAINING_CA_CTRL_MISC,
        training_ca_ctrl_misc1 = TRAINING_CA_CTRL_MISC1,
        training_ca_vref_ctrl = TRAINING_CA_VREF_CTRL,
        training_quse_cors_ctrl = TRAINING_QUSE_CORS_CTRL,
        training_quse_fine_ctrl = TRAINING_QUSE_FINE_CTRL,
        training_quse_ctrl_misc = TRAINING_QUSE_CTRL_MISC,
        training_quse_vref_ctrl = TRAINING_QUSE_VREF_CTRL,
        training_read_fine_ctrl = TRAINING_READ_FINE_CTRL,
        training_read_ctrl_misc = TRAINING_READ_CTRL_MISC,
        training_read_vref_ctrl = TRAINING_READ_VREF_CTRL,
        training_write_fine_ctrl = TRAINING_WRITE_FINE_CTRL,
        training_write_ctrl_misc = TRAINING_WRITE_CTRL_MISC,
        training_write_vref_ctrl = TRAINING_WRITE_VREF_CTRL,
        training_mpc = TRAINING_MPC,
        mrw15 = MRW15,
    }
}
