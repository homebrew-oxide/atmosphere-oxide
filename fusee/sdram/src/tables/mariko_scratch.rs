// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_boot::MarikoSdramParams;
use ams_tegra::pmc::*;

use crate::scratch::{Group, scratch};

pub(crate) static SCRATCH: &[Group] = scratch! { MarikoSdramParams;
    SCRATCH6 {
        emc_clock_source[7:0] => [15:8], emc_clock_source_dll[7:0] => [23:16],
        emc_clock_source[31:29] => [26:24], emc_clock_source_dll[31:29] => [29:27],
        emc_clock_source_dll[11:10] => [31:30],
    }
    SCRATCH7 {
        clk_rst_controller_pllm_misc2_override[9:8] => [1:0],
        clk_rst_controller_pllm_misc2_override[2:1] => [3:2],
        emc_zq_cal_lp_ddr4_warm_boot[31:30] => [5:4], emc_clock_source[27:27] => [6:6],
        emc_clock_source[26:26] => [7:7], emc_clock_source[15:15] => [8:8],
        emc_clock_source[25:25] => [9:9], emc_clock_source[20:19] => [11:10],
        emc_clock_source[16:16] => [12:12],
        clk_rst_controller_pllm_misc2_override[13:13] => [13:13],
        clk_rst_controller_pllm_misc2_override[12:12] => [14:14],
        clk_rst_controller_pllm_misc2_override[11:11] => [15:15],
        clk_rst_controller_pllm_misc2_override[10:10] => [16:16],
        clk_rst_controller_pllm_misc2_override[5:5] => [17:17],
        clk_rst_controller_pllm_misc2_override[4:4] => [18:18],
        clk_rst_controller_pllm_misc2_override[3:3] => [19:19],
        clk_rst_controller_pllm_misc2_override[0:0] => [20:20],
        emc_zq_cal_lp_ddr4_warm_boot[1:0] => [22:21], emc_zq_cal_lp_ddr4_warm_boot[4:4] => [23:23],
        emc_rc[7:0] => [31:24],
    }
    SCRATCH8 { emc_pmacro_bg_bias_ctrl0[13:12] => [31:30] }
    SCRATCH14 {
        emc_fdpd_ctrl_cmd_no_ramp[0:0] => [30:30], emc_cfg_pipe_clk[0:0] => [31:31],
    }
    SCRATCH15 {
        emc_q_rst[6:0] => [26:20], emc_q_rst[20:16] => [31:27],
    }
    SCRATCH16 {
        emc_pmacro_cmd_tx_drv[5:0] => [25:20], emc_pmacro_cmd_tx_drv[13:8] => [31:26],
    }
    SCRATCH17 { emc_fbio_cfg8[27:16] => [31:20] }
    SCRATCH18 { emc_txsr_dll[11:0] => [31:20] }
    SCRATCH19 { emc_txdsrvttgen[11:0] => [31:20] }
    SCRATCH22 { emc_cfg_rsv[31:0] => [31:0] }
    SCRATCH23 { emc_auto_cal_config[31:0] => [31:0] }
    SCRATCH24 { emc_auto_cal_vref_sel0[31:0] => [31:0] }
    SCRATCH25 { emc_pmacro_brick_ctrl_rfu1[31:0] => [31:0] }
    SCRATCH26 { emc_pmacro_brick_ctrl_rfu2[31:0] => [31:0] }
    SCRATCH27 { emc_pmc_scratch1[31:0] => [31:0] }
    SCRATCH28 { emc_pmc_scratch2[31:0] => [31:0] }
    SCRATCH29 { emc_pmc_scratch3[31:0] => [31:0] }
    SCRATCH30 { emc_pmacro_perbit_rfu_ctrl0[31:0] => [31:0] }
    SCRATCH31 { emc_pmacro_perbit_rfu_ctrl1[31:0] => [31:0] }
    SCRATCH32 { emc_pmacro_perbit_rfu_ctrl2[31:0] => [31:0] }
    SCRATCH33 { emc_pmacro_perbit_rfu_ctrl3[31:0] => [31:0] }
    SCRATCH40 { emc_pmacro_perbit_rfu_ctrl4[31:0] => [31:0] }
    SCRATCH42 { emc_pmacro_perbit_rfu_ctrl5[31:0] => [31:0] }
    SCRATCH44 { mc_emem_arb_da_turns[31:0] => [31:0] }
    SCRATCH64 {
        emc_fbio_spare[31:24] => [7:0], emc_fbio_spare[23:16] => [15:8],
        emc_fbio_spare[15:8] => [23:16], emc_fbio_spare[7:2] => [29:24],
        emc_fbio_spare[0:0] => [30:30], mc_emem_arb_misc2[0:0] => [31:31],
    }
    SCRATCH65 {
        mc_emem_arb_misc0[14:0] => [14:0], mc_emem_arb_misc0[30:16] => [29:15],
        mc_da_cfg0[0:0] => [30:30],
    }
    SCRATCH66 {
        emc_fdpd_ctrl_cmd[16:0] => [16:0], emc_fdpd_ctrl_cmd[31:20] => [28:17],
    }
    SCRATCH67 {
        emc_auto_cal_config2[27:0] => [27:0], emc_burst_refresh_num[3:0] => [31:28],
    }
    SCRATCH68 {
        emc_cfg_dig_dll[10:0] => [10:0], emc_cfg_dig_dll[25:12] => [24:11],
        emc_cfg_dig_dll[27:27] => [25:25], emc_cfg_dig_dll[31:30] => [27:26],
        emc_tppd[3:0] => [31:28],
    }
    SCRATCH69 {
        emc_fdpd_ctrl_dq[16:0] => [16:0], emc_fdpd_ctrl_dq[28:20] => [25:17],
        emc_fdpd_ctrl_dq[31:30] => [27:26], emc_r2r[3:0] => [31:28],
    }
    SCRATCH70 {
        emc_pmacro_ib_vref_dq_0[6:0] => [6:0], emc_pmacro_ib_vref_dq_0[14:8] => [13:7],
        emc_pmacro_ib_vref_dq_0[22:16] => [20:14], emc_pmacro_ib_vref_dq_0[30:24] => [27:21],
        emc_w2w[3:0] => [31:28],
    }
    SCRATCH71 {
        emc_pmacro_ib_vref_dq_1[6:0] => [6:0], emc_pmacro_ib_vref_dq_1[14:8] => [13:7],
        emc_pmacro_ib_vref_dq_1[22:16] => [20:14], emc_pmacro_ib_vref_dq_1[30:24] => [27:21],
        emc_pmacro_vttgen_ctrl0[19:16] => [31:28],
    }
    SCRATCH72 {
        emc_pmacro_ib_vref_dqs_0[6:0] => [6:0], emc_pmacro_ib_vref_dqs_0[14:8] => [13:7],
        emc_pmacro_ib_vref_dqs_0[22:16] => [20:14], emc_pmacro_ib_vref_dqs_0[30:24] => [27:21],
    }
    SCRATCH73 {
        emc_pmacro_ib_vref_dqs_1[6:0] => [6:0], emc_pmacro_ib_vref_dqs_1[14:8] => [13:7],
        emc_pmacro_ib_vref_dqs_1[22:16] => [20:14], emc_pmacro_ib_vref_dqs_1[30:24] => [27:21],
    }
    SCRATCH74 {
        emc_pmacro_ddll_short_cmd_0[6:0] => [6:0], emc_pmacro_ddll_short_cmd_0[14:8] => [13:7],
        emc_pmacro_ddll_short_cmd_0[22:16] => [20:14],
        emc_pmacro_ddll_short_cmd_0[30:24] => [27:21],
    }
    SCRATCH75 {
        emc_pmacro_ddll_short_cmd_1[6:0] => [6:0], emc_pmacro_ddll_short_cmd_1[14:8] => [13:7],
        emc_pmacro_ddll_short_cmd_1[22:16] => [20:14],
        emc_pmacro_ddll_short_cmd_1[30:24] => [27:21],
    }
    SCRATCH76 {
        emc_pmacro_dll_cfg0[29:4] => [25:0], emc_rp[5:0] => [31:26],
    }
    SCRATCH77 {
        emc_pmacro_tx_pwrd0[10:0] => [10:0], emc_pmacro_tx_pwrd0[13:12] => [12:11],
        emc_pmacro_tx_pwrd0[26:16] => [23:13], emc_pmacro_tx_pwrd0[29:28] => [25:24],
        emc_r2w[5:0] => [31:26],
    }
    SCRATCH78 {
        emc_pmacro_tx_pwrd1[10:0] => [10:0], emc_pmacro_tx_pwrd1[13:12] => [12:11],
        emc_pmacro_tx_pwrd1[26:16] => [23:13], emc_pmacro_tx_pwrd1[29:28] => [25:24],
        emc_w2r[5:0] => [31:26],
    }
    SCRATCH79 {
        emc_pmacro_tx_pwrd2[10:0] => [10:0], emc_pmacro_tx_pwrd2[13:12] => [12:11],
        emc_pmacro_tx_pwrd2[26:16] => [23:13], emc_pmacro_tx_pwrd2[29:28] => [25:24],
        emc_r2p[5:0] => [31:26],
    }
    SCRATCH80 {
        emc_pmacro_tx_pwrd3[10:0] => [10:0], emc_pmacro_tx_pwrd3[13:12] => [12:11],
        emc_pmacro_tx_pwrd3[26:16] => [23:13], emc_pmacro_tx_pwrd3[29:28] => [25:24],
        emc_ccdmw[5:0] => [31:26],
    }
    SCRATCH81 {
        emc_pmacro_tx_pwrd4[10:0] => [10:0], emc_pmacro_tx_pwrd4[13:12] => [12:11],
        emc_pmacro_tx_pwrd4[26:16] => [23:13], emc_pmacro_tx_pwrd4[29:28] => [25:24],
        emc_rd_rcd[5:0] => [31:26],
    }
    SCRATCH82 {
        emc_pmacro_tx_pwrd5[10:0] => [10:0], emc_pmacro_tx_pwrd5[13:12] => [12:11],
        emc_pmacro_tx_pwrd5[26:16] => [23:13], emc_pmacro_tx_pwrd5[29:28] => [25:24],
        emc_wr_rcd[5:0] => [31:26],
    }
    SCRATCH83 {
        emc_auto_cal_channel[5:0] => [5:0], emc_auto_cal_channel[11:8] => [9:6],
        emc_auto_cal_channel[27:16] => [21:10], emc_auto_cal_channel[31:29] => [24:22],
        emc_config_sample_delay[6:0] => [31:25],
    }
    SCRATCH84 {
        emc_pmacro_rx_term[5:0] => [5:0], emc_pmacro_rx_term[13:8] => [11:6],
        emc_pmacro_rx_term[21:16] => [17:12], emc_pmacro_rx_term[29:24] => [23:18],
        emc_sel_dpd_ctrl[5:2] => [27:24], emc_sel_dpd_ctrl[8:8] => [28:28],
        emc_sel_dpd_ctrl[18:16] => [31:29],
    }
    SCRATCH85 {
        emc_pmacro_dq_tx_drv[5:0] => [5:0], emc_pmacro_dq_tx_drv[13:8] => [11:6],
        emc_pmacro_dq_tx_drv[21:16] => [17:12], emc_pmacro_dq_tx_drv[29:24] => [23:18],
        emc_obdly[5:0] => [29:24], emc_obdly[29:28] => [31:30],
    }
    SCRATCH86 {
        emc_pmacro_ca_tx_drv[5:0] => [5:0], emc_pmacro_ca_tx_drv[13:8] => [11:6],
        emc_pmacro_ca_tx_drv[21:16] => [17:12], emc_pmacro_ca_tx_drv[29:24] => [23:18],
        emc_pmacro_vttgen_ctrl1[15:10] => [29:24], emc_pmacro_vttgen_ctrl1[21:20] => [31:30],
    }
    SCRATCH87 {
        emc_pmacro_zctrl[27:4] => [23:0], emc_pmacro_vttgen_ctrl2[23:16] => [31:24],
    }
    SCRATCH88 {
        emc_zcal_interval[23:10] => [13:0], emc_zcal_interval[9:0] => [23:14],
        mc_emem_arb_timing_rc[7:0] => [31:24],
    }
    SCRATCH89 {
        emc_data_brlshft0[23:0] => [23:0], mc_emem_arb_rsv[7:0] => [31:24],
    }
    SCRATCH90 { emc_data_brlshft1[23:0] => [23:0] }
    SCRATCH91 { emc_dqs_brlshft0[23:0] => [23:0] }
    SCRATCH92 { emc_dqs_brlshft1[23:0] => [23:0] }
    SCRATCH93 {
        emc_swizzle_rank0_byte0[2:0] => [2:0], emc_swizzle_rank0_byte0[6:4] => [5:3],
        emc_swizzle_rank0_byte0[10:8] => [8:6], emc_swizzle_rank0_byte0[14:12] => [11:9],
        emc_swizzle_rank0_byte0[18:16] => [14:12], emc_swizzle_rank0_byte0[22:20] => [17:15],
        emc_swizzle_rank0_byte0[26:24] => [20:18], emc_swizzle_rank0_byte0[30:28] => [23:21],
    }
    SCRATCH94 {
        emc_swizzle_rank0_byte1[2:0] => [2:0], emc_swizzle_rank0_byte1[6:4] => [5:3],
        emc_swizzle_rank0_byte1[10:8] => [8:6], emc_swizzle_rank0_byte1[14:12] => [11:9],
        emc_swizzle_rank0_byte1[18:16] => [14:12], emc_swizzle_rank0_byte1[22:20] => [17:15],
        emc_swizzle_rank0_byte1[26:24] => [20:18], emc_swizzle_rank0_byte1[30:28] => [23:21],
        emc_ras[6:0] => [30:24], emc_cfg[4:4] => [31:31],
    }
    SCRATCH95 {
        emc_swizzle_rank0_byte2[2:0] => [2:0], emc_swizzle_rank0_byte2[6:4] => [5:3],
        emc_swizzle_rank0_byte2[10:8] => [8:6], emc_swizzle_rank0_byte2[14:12] => [11:9],
        emc_swizzle_rank0_byte2[18:16] => [14:12], emc_swizzle_rank0_byte2[22:20] => [17:15],
        emc_swizzle_rank0_byte2[26:24] => [20:18], emc_swizzle_rank0_byte2[30:28] => [23:21],
        emc_w2p[6:0] => [30:24], emc_cfg[5:5] => [31:31],
    }
    SCRATCH96 {
        emc_swizzle_rank0_byte3[2:0] => [2:0], emc_swizzle_rank0_byte3[6:4] => [5:3],
        emc_swizzle_rank0_byte3[10:8] => [8:6], emc_swizzle_rank0_byte3[14:12] => [11:9],
        emc_swizzle_rank0_byte3[18:16] => [14:12], emc_swizzle_rank0_byte3[22:20] => [17:15],
        emc_swizzle_rank0_byte3[26:24] => [20:18], emc_swizzle_rank0_byte3[30:28] => [23:21],
        emc_q_safe[6:0] => [30:24], emc_cfg[6:6] => [31:31],
    }
    SCRATCH97 {
        emc_swizzle_rank1_byte0[2:0] => [2:0], emc_swizzle_rank1_byte0[6:4] => [5:3],
        emc_swizzle_rank1_byte0[10:8] => [8:6], emc_swizzle_rank1_byte0[14:12] => [11:9],
        emc_swizzle_rank1_byte0[18:16] => [14:12], emc_swizzle_rank1_byte0[22:20] => [17:15],
        emc_swizzle_rank1_byte0[26:24] => [20:18], emc_swizzle_rank1_byte0[30:28] => [23:21],
        emc_rdv[6:0] => [30:24], emc_cfg[7:7] => [31:31],
    }
    SCRATCH98 {
        emc_swizzle_rank1_byte1[2:0] => [2:0], emc_swizzle_rank1_byte1[6:4] => [5:3],
        emc_swizzle_rank1_byte1[10:8] => [8:6], emc_swizzle_rank1_byte1[14:12] => [11:9],
        emc_swizzle_rank1_byte1[18:16] => [14:12], emc_swizzle_rank1_byte1[22:20] => [17:15],
        emc_swizzle_rank1_byte1[26:24] => [20:18], emc_swizzle_rank1_byte1[30:28] => [23:21],
        emc_rw2_pden[6:0] => [30:24], emc_cfg[8:8] => [31:31],
    }
    SCRATCH99 {
        emc_swizzle_rank1_byte2[2:0] => [2:0], emc_swizzle_rank1_byte2[6:4] => [5:3],
        emc_swizzle_rank1_byte2[10:8] => [8:6], emc_swizzle_rank1_byte2[14:12] => [11:9],
        emc_swizzle_rank1_byte2[18:16] => [14:12], emc_swizzle_rank1_byte2[22:20] => [17:15],
        emc_swizzle_rank1_byte2[26:24] => [20:18], emc_swizzle_rank1_byte2[30:28] => [23:21],
        emc_tfaw[6:0] => [30:24], emc_cfg[9:9] => [31:31],
    }
    SCRATCH100 {
        emc_swizzle_rank1_byte3[2:0] => [2:0], emc_swizzle_rank1_byte3[6:4] => [5:3],
        emc_swizzle_rank1_byte3[10:8] => [8:6], emc_swizzle_rank1_byte3[14:12] => [11:9],
        emc_swizzle_rank1_byte3[18:16] => [14:12], emc_swizzle_rank1_byte3[22:20] => [17:15],
        emc_swizzle_rank1_byte3[26:24] => [20:18], emc_swizzle_rank1_byte3[30:28] => [23:21],
        emc_t_clk_stable[6:0] => [30:24], emc_cfg[18:18] => [31:31],
    }
    SCRATCH101 {
        emc_cfg_pipe2[11:0] => [11:0], emc_cfg_pipe2[27:16] => [23:12], emc_trtm[6:0] => [30:24],
        emc_cfg[21:21] => [31:31],
    }
    SCRATCH102 {
        emc_cfg_pipe1[11:0] => [11:0], emc_cfg_pipe1[27:16] => [23:12], emc_twtm[6:0] => [30:24],
        emc_cfg[22:22] => [31:31],
    }
    SCRATCH103 {
        emc_pmacro_ddll_pwrd0[4:1] => [3:0], emc_pmacro_ddll_pwrd0[7:6] => [5:4],
        emc_pmacro_ddll_pwrd0[12:9] => [9:6], emc_pmacro_ddll_pwrd0[15:14] => [11:10],
        emc_pmacro_ddll_pwrd0[20:17] => [15:12], emc_pmacro_ddll_pwrd0[23:22] => [17:16],
        emc_pmacro_ddll_pwrd0[28:25] => [21:18], emc_pmacro_ddll_pwrd0[31:30] => [23:22],
        emc_tratm[6:0] => [30:24], emc_cfg[23:23] => [31:31],
    }
    SCRATCH104 {
        emc_pmacro_ddll_pwrd1[4:1] => [3:0], emc_pmacro_ddll_pwrd1[7:6] => [5:4],
        emc_pmacro_ddll_pwrd1[12:9] => [9:6], emc_pmacro_ddll_pwrd1[15:14] => [11:10],
        emc_pmacro_ddll_pwrd1[20:17] => [15:12], emc_pmacro_ddll_pwrd1[23:22] => [17:16],
        emc_pmacro_ddll_pwrd1[28:25] => [21:18], emc_pmacro_ddll_pwrd1[31:30] => [23:22],
        emc_twatm[6:0] => [30:24], emc_cfg[24:24] => [31:31],
    }
    SCRATCH105 {
        emc_pmacro_ddll_pwrd2[4:1] => [3:0], emc_pmacro_ddll_pwrd2[7:6] => [5:4],
        emc_pmacro_ddll_pwrd2[12:9] => [9:6], emc_pmacro_ddll_pwrd2[15:14] => [11:10],
        emc_pmacro_ddll_pwrd2[20:17] => [15:12], emc_pmacro_ddll_pwrd2[23:22] => [17:16],
        emc_pmacro_ddll_pwrd2[28:25] => [21:18], emc_pmacro_ddll_pwrd2[31:30] => [23:22],
        emc_tr2ref[6:0] => [30:24], emc_cfg[25:25] => [31:31],
    }
    SCRATCH106 {
        emc_pmacro_ddll_periodic_offset[5:0] => [5:0],
        emc_pmacro_ddll_periodic_offset[16:8] => [14:6],
        emc_pmacro_ddll_periodic_offset[28:20] => [23:15], emc_pdex2_mrr[6:0] => [30:24],
        emc_cfg[26:26] => [31:31],
    }
    SCRATCH107 {
        mc_emem_arb_da_covers[23:0] => [23:0], emc_clken_override[3:1] => [26:24],
        emc_clken_override[8:6] => [29:27], emc_clken_override[16:16] => [30:30],
        emc_cfg[28:28] => [31:31],
    }
    SCRATCH108 {
        emc_xm2_comp_pad_ctrl[1:0] => [1:0], emc_xm2_comp_pad_ctrl[6:4] => [4:2],
        emc_xm2_comp_pad_ctrl[9:9] => [5:5], emc_xm2_comp_pad_ctrl[19:11] => [14:6],
        emc_xm2_comp_pad_ctrl[31:24] => [22:15], emc_rfc_pb[8:0] => [31:23],
    }
    SCRATCH109 {
        emc_auto_cal_config3[6:0] => [6:0], emc_auto_cal_config3[14:8] => [13:7],
        emc_auto_cal_config3[23:16] => [21:14], emc_cfg_update[2:0] => [24:22],
        emc_cfg_update[10:8] => [27:25], emc_cfg_update[31:28] => [31:28],
    }
    SCRATCH110 {
        emc_auto_cal_config4[6:0] => [6:0], emc_auto_cal_config4[14:8] => [13:7],
        emc_auto_cal_config4[23:16] => [21:14], emc_rfc[9:0] => [31:22],
    }
    SCRATCH111 {
        emc_auto_cal_config5[6:0] => [6:0], emc_auto_cal_config5[14:8] => [13:7],
        emc_auto_cal_config5[23:16] => [21:14], emc_txsr[9:0] => [31:22],
    }
    SCRATCH112 {
        emc_auto_cal_config6[6:0] => [6:0], emc_auto_cal_config6[14:8] => [13:7],
        emc_auto_cal_config6[23:16] => [21:14], emc_mc2_emc_q[2:0] => [24:22],
        emc_mc2_emc_q[10:8] => [27:25], emc_mc2_emc_q[27:24] => [31:28],
    }
    SCRATCH113 {
        emc_auto_cal_config7[6:0] => [6:0], emc_auto_cal_config7[14:8] => [13:7],
        emc_auto_cal_config7[23:16] => [21:14], mc_emem_arb_ring1_throttle[4:0] => [26:22],
        mc_emem_arb_ring1_throttle[20:16] => [31:27],
    }
    SCRATCH114 {
        emc_auto_cal_config8[6:0] => [6:0], emc_auto_cal_config8[14:8] => [13:7],
        emc_auto_cal_config8[23:16] => [21:14],
    }
    SCRATCH115 {
        emc_fbio_cfg7[21:0] => [21:0], emc_ar2_pden[8:0] => [30:22], emc_cfg[29:29] => [31:31],
    }
    SCRATCH123 {
        emc_pmacro_quse_ddll_rank0_0[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank0_0[26:16] => [21:11], emc_rfc_slr[8:0] => [30:22],
        emc_cfg[30:30] => [31:31],
    }
    SCRATCH124 {
        emc_pmacro_quse_ddll_rank0_1[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank0_1[26:16] => [21:11], emc_ibdly[6:0] => [28:22],
        emc_ibdly[29:28] => [30:29], emc_cfg[31:31] => [31:31],
    }
    SCRATCH125 {
        emc_pmacro_quse_ddll_rank0_2[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank0_2[26:16] => [21:11], mc_emem_arb_timing_rfcpb[8:0] => [30:22],
        emc_fbio_cfg5[4:4] => [31:31],
    }
    SCRATCH126 {
        emc_pmacro_quse_ddll_rank0_3[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank0_3[26:16] => [21:11], emc_auto_cal_config9[6:0] => [28:22],
        emc_fbio_cfg5[15:13] => [31:29],
    }
    SCRATCH127 {
        emc_pmacro_quse_ddll_rank0_4[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank0_4[26:16] => [21:11], emc_rdv_mask[6:0] => [28:22],
        emc_cfg2[5:3] => [31:29],
    }
    SCRATCH128 {
        emc_pmacro_quse_ddll_rank0_5[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank0_5[26:16] => [21:11], emc_rdv_early_mask[6:0] => [28:22],
        emc_pmacro_cmd_pad_tx_ctrl[4:2] => [31:29],
    }
    SCRATCH129 {
        emc_pmacro_quse_ddll_rank1_0[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank1_0[26:16] => [21:11], emc_rdv_early[6:0] => [28:22],
        emc_pmacro_cmd_pad_tx_ctrl[9:7] => [31:29],
    }
    SCRATCH130 {
        emc_pmacro_quse_ddll_rank1_1[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank1_1[26:16] => [21:11], emc_quse_width[4:0] => [26:22],
        emc_quse_width[29:28] => [28:27], emc_pmacro_cmd_pad_tx_ctrl[14:12] => [31:29],
    }
    SCRATCH131 {
        emc_pmacro_quse_ddll_rank1_2[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank1_2[26:16] => [21:11], emc_pmacro_ddll_short_cmd_2[6:0] => [28:22],
        emc_pmacro_cmd_pad_tx_ctrl[19:17] => [31:29],
    }
    SCRATCH132 {
        emc_pmacro_quse_ddll_rank1_3[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank1_3[26:16] => [21:11], emc_pmacro_cmd_rx_term_mode[1:0] => [23:22],
        emc_pmacro_cmd_rx_term_mode[5:4] => [25:24], emc_pmacro_cmd_rx_term_mode[9:8] => [27:26],
        emc_pmacro_cmd_rx_term_mode[13:13] => [28:28], emc_pmacro_data_pad_tx_ctrl[4:2] => [31:29],
    }
    SCRATCH133 {
        emc_pmacro_quse_ddll_rank1_4[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank1_4[26:16] => [21:11],
        emc_pmacro_data_rx_term_mode[1:0] => [23:22], emc_pmacro_data_rx_term_mode[5:4] => [25:24],
        emc_pmacro_data_rx_term_mode[9:8] => [27:26],
        emc_pmacro_data_rx_term_mode[13:13] => [28:28], emc_pmacro_data_pad_tx_ctrl[9:7] => [31:29],
    }
    SCRATCH134 {
        emc_pmacro_quse_ddll_rank1_5[10:0] => [10:0],
        emc_pmacro_quse_ddll_rank1_5[26:16] => [21:11], mc_emem_arb_timing_rp[6:0] => [28:22],
        emc_pmacro_data_pad_tx_ctrl[14:12] => [31:29],
    }
    SCRATCH135 {
        emc_pmacro_ob_ddll_long_dq_rank0_0[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank0_0[26:16] => [21:11],
        mc_emem_arb_timing_ras[6:0] => [28:22], emc_pmacro_data_pad_tx_ctrl[19:17] => [31:29],
    }
    SCRATCH136 {
        emc_pmacro_ob_ddll_long_dq_rank0_1[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank0_1[26:16] => [21:11],
        mc_emem_arb_timing_faw[6:0] => [28:22], emc_cfg[17:16] => [30:29],
        emc_fbio_cfg5[8:8] => [31:31],
    }
    SCRATCH137 {
        emc_pmacro_ob_ddll_long_dq_rank0_2[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank0_2[26:16] => [21:11],
        mc_emem_arb_timing_rap2_pre[6:0] => [28:22], emc_fbio_cfg5[1:0] => [30:29],
        emc_fbio_cfg5[10:10] => [31:31],
    }
    SCRATCH138 {
        emc_pmacro_ob_ddll_long_dq_rank0_3[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank0_3[26:16] => [21:11],
        mc_emem_arb_timing_wap2_pre[6:0] => [28:22], emc_fbio_cfg5[3:2] => [30:29],
        emc_fbio_cfg5[12:12] => [31:31],
    }
    SCRATCH139 {
        emc_pmacro_ob_ddll_long_dq_rank0_4[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank0_4[26:16] => [21:11],
        mc_emem_arb_timing_r2_w[6:0] => [28:22], emc_cfg2[27:26] => [30:29],
        emc_fbio_cfg5[24:24] => [31:31],
    }
    SCRATCH140 {
        emc_pmacro_ob_ddll_long_dq_rank0_5[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank0_5[26:16] => [21:11],
        mc_emem_arb_timing_w2_r[6:0] => [28:22], emc_fbio_cfg5[27:25] => [31:29],
    }
    SCRATCH141 {
        emc_pmacro_ob_ddll_long_dq_rank1_0[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank1_0[26:16] => [21:11], emc_wdv[5:0] => [27:22],
        emc_fbio_cfg5[23:20] => [31:28],
    }
    SCRATCH142 {
        emc_pmacro_ob_ddll_long_dq_rank1_1[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank1_1[26:16] => [21:11], emc_q_use[5:0] => [27:22],
        emc_fbio_cfg5[28:28] => [28:28], emc_fbio_cfg5[31:30] => [30:29], emc_cfg2[0:0] => [31:31],
    }
    SCRATCH143 {
        emc_pmacro_ob_ddll_long_dq_rank1_2[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank1_2[26:16] => [21:11], emc_pd_ex2_wr[5:0] => [27:22],
        emc_cfg2[2:1] => [29:28], emc_cfg2[7:7] => [30:30], emc_cfg2[10:10] => [31:31],
    }
    SCRATCH144 {
        emc_pmacro_ob_ddll_long_dq_rank1_3[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank1_3[26:16] => [21:11], emc_pd_ex2_rd[5:0] => [27:22],
        emc_cfg2[11:11] => [28:28], emc_cfg2[16:14] => [31:29],
    }
    SCRATCH145 {
        emc_pmacro_ob_ddll_long_dq_rank1_4[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank1_4[26:16] => [21:11], emc_pdex2_cke[5:0] => [27:22],
        emc_cfg2[20:20] => [28:28], emc_cfg2[24:22] => [31:29],
    }
    SCRATCH146 {
        emc_pmacro_ob_ddll_long_dq_rank1_5[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dq_rank1_5[26:16] => [21:11], emc_p_chg2_pden[5:0] => [27:22],
        emc_cfg2[25:25] => [28:28], emc_cfg2[30:28] => [31:29],
    }
    SCRATCH147 {
        emc_pmacro_ob_ddll_long_dqs_rank0_0[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank0_0[26:16] => [21:11], emc_act2_pden[5:0] => [27:22],
        emc_cfg2[31:31] => [28:28], emc_cfg_pipe[2:0] => [31:29],
    }
    SCRATCH148 {
        emc_pmacro_ob_ddll_long_dqs_rank0_1[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank0_1[26:16] => [21:11], emc_cke2_pden[5:0] => [27:22],
        emc_cfg_pipe[6:3] => [31:28],
    }
    SCRATCH149 {
        emc_pmacro_ob_ddll_long_dqs_rank0_2[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank0_2[26:16] => [21:11], emc_tcke[5:0] => [27:22],
        emc_cfg_pipe[10:7] => [31:28],
    }
    SCRATCH150 {
        emc_pmacro_ob_ddll_long_dqs_rank0_3[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank0_3[26:16] => [21:11], emc_trpab[5:0] => [27:22],
        emc_cfg_pipe[11:11] => [28:28], emc_cfg_pipe[18:16] => [31:29],
    }
    SCRATCH151 {
        emc_pmacro_ob_ddll_long_dqs_rank0_4[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank0_4[26:16] => [21:11], emc_e_input[5:0] => [27:22],
        emc_cfg_pipe[22:19] => [31:28],
    }
    SCRATCH152 {
        emc_pmacro_ob_ddll_long_dqs_rank0_5[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank0_5[26:16] => [21:11], emc_e_input_duration[5:0] => [27:22],
        emc_cfg_pipe[26:23] => [31:28],
    }
    SCRATCH153 {
        emc_pmacro_ob_ddll_long_dqs_rank1_0[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank1_0[26:16] => [21:11], emc_puterm_extra[5:0] => [27:22],
        emc_cfg_pipe[27:27] => [28:28], emc_pmacro_tx_sel_clk_src0[2:0] => [31:29],
    }
    SCRATCH154 {
        emc_pmacro_ob_ddll_long_dqs_rank1_1[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank1_1[26:16] => [21:11], emc_tckesr[5:0] => [27:22],
        emc_pmacro_tx_sel_clk_src0[6:3] => [31:28],
    }
    SCRATCH155 {
        emc_pmacro_ob_ddll_long_dqs_rank1_2[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank1_2[26:16] => [21:11], emc_tpd[5:0] => [27:22],
        emc_pmacro_tx_sel_clk_src0[10:7] => [31:28],
    }
    SCRATCH156 {
        emc_pmacro_ob_ddll_long_dqs_rank1_3[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank1_3[26:16] => [21:11], emc_wdv_mask[5:0] => [27:22],
        emc_pmacro_tx_sel_clk_src0[19:16] => [31:28],
    }
    SCRATCH157 {
        emc_pmacro_ob_ddll_long_dqs_rank1_4[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank1_4[26:16] => [21:11], emc_wdv_chk[5:0] => [27:22],
        emc_pmacro_tx_sel_clk_src0[23:20] => [31:28],
    }
    SCRATCH158 {
        emc_pmacro_ob_ddll_long_dqs_rank1_5[10:0] => [10:0],
        emc_pmacro_ob_ddll_long_dqs_rank1_5[26:16] => [21:11], emc_cmd_brlshft0[5:0] => [27:22],
        emc_pmacro_tx_sel_clk_src0[26:24] => [30:28], emc_pmacro_tx_sel_clk_src1[0:0] => [31:31],
    }
    SCRATCH159 {
        emc_pmacro_ib_ddll_long_dqs_rank0_0[10:0] => [10:0],
        emc_pmacro_ib_ddll_long_dqs_rank0_0[26:16] => [21:11], emc_cmd_brlshft1[5:0] => [27:22],
        emc_pmacro_tx_sel_clk_src1[4:1] => [31:28],
    }
    SCRATCH160 {
        emc_pmacro_ib_ddll_long_dqs_rank0_1[10:0] => [10:0],
        emc_pmacro_ib_ddll_long_dqs_rank0_1[26:16] => [21:11], emc_cmd_brlshft2[5:0] => [27:22],
        emc_pmacro_tx_sel_clk_src1[8:5] => [31:28],
    }
    SCRATCH161 {
        emc_pmacro_ib_ddll_long_dqs_rank0_2[10:0] => [10:0],
        emc_pmacro_ib_ddll_long_dqs_rank0_2[26:16] => [21:11], emc_cmd_brlshft3[5:0] => [27:22],
        emc_pmacro_tx_sel_clk_src1[10:9] => [29:28], emc_pmacro_tx_sel_clk_src1[17:16] => [31:30],
    }
    SCRATCH162 {
        emc_pmacro_ib_ddll_long_dqs_rank0_3[10:0] => [10:0],
        emc_pmacro_ib_ddll_long_dqs_rank0_3[26:16] => [21:11], emc_wev[5:0] => [27:22],
        emc_pmacro_tx_sel_clk_src1[21:18] => [31:28],
    }
    SCRATCH163 {
        emc_pmacro_ib_ddll_long_dqs_rank1_0[10:0] => [10:0],
        emc_pmacro_ib_ddll_long_dqs_rank1_0[26:16] => [21:11], emc_wsv[5:0] => [27:22],
        emc_pmacro_tx_sel_clk_src1[25:22] => [31:28],
    }
    SCRATCH164 {
        emc_pmacro_ib_ddll_long_dqs_rank1_1[10:0] => [10:0],
        emc_pmacro_ib_ddll_long_dqs_rank1_1[26:16] => [21:11], emc_cfg3[2:0] => [24:22],
        emc_cfg3[6:4] => [27:25], emc_pmacro_tx_sel_clk_src1[26:26] => [28:28],
        emc_pmacro_tx_sel_clk_src3[2:0] => [31:29],
    }
    SCRATCH165 {
        emc_pmacro_ib_ddll_long_dqs_rank1_2[10:0] => [10:0],
        emc_pmacro_ib_ddll_long_dqs_rank1_2[26:16] => [21:11], emc_puterm_width[31:31] => [22:22],
        emc_puterm_width[4:0] => [27:23], emc_pmacro_tx_sel_clk_src3[6:3] => [31:28],
    }
    SCRATCH166 {
        emc_pmacro_ib_ddll_long_dqs_rank1_3[10:0] => [10:0],
        emc_pmacro_ib_ddll_long_dqs_rank1_3[26:16] => [21:11],
        mc_emem_arb_timing_rcd[5:0] => [27:22], emc_pmacro_tx_sel_clk_src3[10:7] => [31:28],
    }
    SCRATCH167 {
        emc_pmacro_ddll_long_cmd_0[10:0] => [10:0], emc_pmacro_ddll_long_cmd_0[26:16] => [21:11],
        mc_emem_arb_timing_ccdmw[5:0] => [27:22], emc_pmacro_tx_sel_clk_src3[19:16] => [31:28],
    }
    SCRATCH168 {
        emc_pmacro_ddll_long_cmd_1[10:0] => [10:0], emc_pmacro_ddll_long_cmd_1[26:16] => [21:11],
        mc_emem_arb_override[27:27] => [22:22], mc_emem_arb_override[26:26] => [23:23],
        mc_emem_arb_override[16:16] => [24:24], mc_emem_arb_override[10:10] => [25:25],
        mc_emem_arb_override[4:4] => [26:26], mc_emem_arb_override[3:3] => [27:27],
        emc_pmacro_tx_sel_clk_src3[23:20] => [31:28],
    }
    SCRATCH169 {
        emc_pmacro_ddll_long_cmd_2[10:0] => [10:0], emc_pmacro_ddll_long_cmd_2[26:16] => [21:11],
        emc_rrd[4:0] => [26:22], emc_rext[4:0] => [31:27],
    }
    SCRATCH170 {
        emc_pmacro_ddll_long_cmd_3[10:0] => [10:0], emc_pmacro_ddll_long_cmd_3[26:16] => [21:11],
        emc_t_clk_stop[4:0] => [26:22], emc_wext[4:0] => [31:27],
    }
    SCRATCH171 {
        emc_pmacro_perbit_fgcg_ctrl0[10:0] => [10:0],
        emc_pmacro_perbit_fgcg_ctrl0[26:16] => [21:11], emc_refctrl2[0:0] => [22:22],
        emc_refctrl2[26:24] => [25:23], emc_refctrl2[31:31] => [26:26],
        emc_we_duration[4:0] => [31:27],
    }
    SCRATCH172 {
        emc_pmacro_perbit_fgcg_ctrl1[10:0] => [10:0],
        emc_pmacro_perbit_fgcg_ctrl1[26:16] => [21:11], emc_ws_duration[4:0] => [26:22],
        emc_pmacro_pad_cfg_ctrl[0:0] => [27:27], emc_pmacro_pad_cfg_ctrl[9:9] => [28:28],
        emc_pmacro_pad_cfg_ctrl[13:13] => [29:29], emc_pmacro_pad_cfg_ctrl[17:16] => [31:30],
    }
    SCRATCH173 {
        emc_pmacro_perbit_fgcg_ctrl2[10:0] => [10:0],
        emc_pmacro_perbit_fgcg_ctrl2[26:16] => [21:11], mc_emem_arb_timing_rrd[4:0] => [26:22],
        mc_emem_arb_timing_r2_r[4:0] => [31:27],
    }
    SCRATCH174 {
        emc_pmacro_perbit_fgcg_ctrl3[10:0] => [10:0],
        emc_pmacro_perbit_fgcg_ctrl3[26:16] => [21:11], mc_emem_arb_timing_w2_w[4:0] => [26:22],
        emc_pmacro_tx_sel_clk_src3[26:24] => [29:27], emc_pmacro_tx_sel_clk_src2[1:0] => [31:30],
    }
    SCRATCH175 {
        emc_pmacro_perbit_fgcg_ctrl4[10:0] => [10:0],
        emc_pmacro_perbit_fgcg_ctrl4[26:16] => [21:11], emc_pmacro_tx_sel_clk_src2[10:2] => [30:22],
        emc_pmacro_tx_sel_clk_src2[16:16] => [31:31],
    }
    SCRATCH176 {
        emc_pmacro_perbit_fgcg_ctrl5[10:0] => [10:0],
        emc_pmacro_perbit_fgcg_ctrl5[26:16] => [21:11],
        emc_pmacro_tx_sel_clk_src2[26:17] => [31:22],
    }
    SCRATCH177 {
        mc_emem_arb_cfg[8:0] => [8:0], mc_emem_arb_cfg[20:16] => [13:9],
        mc_emem_arb_cfg[31:24] => [21:14], emc_pmacro_tx_sel_clk_src4[9:0] => [31:22],
    }
    SCRATCH178 {
        mc_emem_arb_misc1[12:0] => [12:0], mc_emem_arb_misc1[25:21] => [17:13],
        mc_emem_arb_misc1[31:28] => [21:18], emc_pmacro_tx_sel_clk_src4[10:10] => [22:22],
        emc_pmacro_tx_sel_clk_src4[24:16] => [31:23],
    }
    SCRATCH179 {
        emc_mrs_wait_cnt2[9:0] => [9:0], emc_mrs_wait_cnt2[26:16] => [20:10],
        emc_odt_write[5:0] => [26:21], emc_odt_write[11:8] => [30:27],
        emc_odt_write[31:31] => [31:31],
    }
    SCRATCH180 {
        emc_mrs_wait_cnt[9:0] => [9:0], emc_mrs_wait_cnt[26:16] => [20:10],
        emc_pmacro_ib_rxrt[10:0] => [31:21],
    }
    SCRATCH181 {
        emc_auto_cal_interval[20:0] => [20:0], emc_pmacro_ddll_long_cmd_4[10:0] => [31:21],
    }
    SCRATCH182 {
        mc_emem_arb_refpb_hp_ctrl[6:0] => [6:0], mc_emem_arb_refpb_hp_ctrl[14:8] => [13:7],
        mc_emem_arb_refpb_hp_ctrl[22:16] => [20:14], mc_emem_arb_outstanding_req[8:0] => [29:21],
        mc_emem_arb_outstanding_req[31:30] => [31:30],
    }
    SCRATCH183 {
        emc_xm2_comp_pad_ctrl2[5:0] => [5:0], emc_xm2_comp_pad_ctrl2[17:12] => [11:6],
        emc_xm2_comp_pad_ctrl2[21:20] => [13:12], emc_xm2_comp_pad_ctrl2[29:24] => [19:14],
        emc_pmacro_cmd_ctrl0[0:0] => [20:20], emc_pmacro_cmd_ctrl0[5:4] => [22:21],
        emc_pmacro_cmd_ctrl0[8:8] => [23:23], emc_pmacro_cmd_ctrl0[13:12] => [25:24],
        emc_pmacro_cmd_ctrl0[16:16] => [26:26], emc_pmacro_cmd_ctrl0[21:20] => [28:27],
        emc_pmacro_cmd_ctrl0[24:24] => [29:29], emc_pmacro_cmd_ctrl0[29:28] => [31:30],
    }
    SCRATCH184 {
        emc_cfg_dig_dll_1[19:0] => [19:0], emc_pmacro_cmd_ctrl1[0:0] => [20:20],
        emc_pmacro_cmd_ctrl1[5:4] => [22:21], emc_pmacro_cmd_ctrl1[8:8] => [23:23],
        emc_pmacro_cmd_ctrl1[13:12] => [25:24], emc_pmacro_cmd_ctrl1[16:16] => [26:26],
        emc_pmacro_cmd_ctrl1[21:20] => [28:27], emc_pmacro_cmd_ctrl1[24:24] => [29:29],
        emc_pmacro_cmd_ctrl1[29:28] => [31:30],
    }
    SCRATCH185 {
        emc_quse_brlshft0[19:0] => [19:0], emc_pmacro_cmd_ctrl2[0:0] => [20:20],
        emc_pmacro_cmd_ctrl2[5:4] => [22:21], emc_pmacro_cmd_ctrl2[8:8] => [23:23],
        emc_pmacro_cmd_ctrl2[13:12] => [25:24], emc_pmacro_cmd_ctrl2[16:16] => [26:26],
        emc_pmacro_cmd_ctrl2[21:20] => [28:27], emc_pmacro_cmd_ctrl2[24:24] => [29:29],
        emc_pmacro_cmd_ctrl2[29:28] => [31:30],
    }
    SCRATCH186 {
        emc_quse_brlshft1[19:0] => [19:0], emc_pmacro_dsr_vttgen_ctrl0[3:0] => [23:20],
        emc_pmacro_dsr_vttgen_ctrl0[15:8] => [31:24],
    }
    SCRATCH187 {
        emc_quse_brlshft2[19:0] => [19:0], emc_pmacro_perbit_rfu1_ctrl0[5:0] => [25:20],
        emc_pmacro_perbit_rfu1_ctrl0[21:16] => [31:26],
    }
    SCRATCH188 {
        emc_quse_brlshft3[19:0] => [19:0], emc_pmacro_perbit_rfu1_ctrl1[5:0] => [25:20],
        emc_pmacro_perbit_rfu1_ctrl1[21:16] => [31:26],
    }
    SCRATCH189 {
        emc_dbg[4:0] => [4:0], emc_dbg[13:9] => [9:5], emc_dbg[31:24] => [17:10],
        emc_t_ref_bw[13:0] => [31:18],
    }
    SCRATCH191 {
        emc_zcal_wait_cnt[10:0] => [10:0], emc_zcal_wait_cnt[21:16] => [16:11],
        emc_zcal_wait_cnt[31:31] => [17:17], emc_qpop[6:0] => [24:18], emc_qpop[22:16] => [31:25],
    }
    SCRATCH192 {
        emc_zcal_mrw_cmd[7:0] => [7:0], emc_zcal_mrw_cmd[23:16] => [15:8],
        emc_zcal_mrw_cmd[31:30] => [17:16], emc_pmacro_autocal_cfg_common[5:0] => [23:18],
        emc_pmacro_autocal_cfg_common[13:8] => [29:24],
        emc_pmacro_autocal_cfg_common[16:16] => [30:30],
        emc_pmacro_tx_sel_clk_src4[25:25] => [31:31],
    }
    SCRATCH193 {
        emc_pmacro_dll_cfg1[10:0] => [10:0], emc_pmacro_dll_cfg1[13:12] => [12:11],
        emc_pmacro_dll_cfg1[17:16] => [14:13], emc_pmacro_dll_cfg1[21:20] => [16:15],
        emc_pmacro_dll_cfg1[24:24] => [17:17], emc_pmacro_perbit_rfu1_ctrl2[5:0] => [23:18],
        emc_pmacro_perbit_rfu1_ctrl2[21:16] => [29:24],
        emc_pmacro_tx_sel_clk_src4[26:26] => [30:30], emc_pmacro_tx_sel_clk_src5[0:0] => [31:31],
    }
    SCRATCH194 {
        emc_pmacro_cmd_brick_ctrl_fdpd[17:0] => [17:0],
        emc_pmacro_perbit_rfu1_ctrl3[5:0] => [23:18],
        emc_pmacro_perbit_rfu1_ctrl3[21:16] => [29:24], emc_pmacro_tx_sel_clk_src5[2:1] => [31:30],
    }
    SCRATCH195 {
        emc_pmacro_data_brick_ctrl_fdpd[17:0] => [17:0],
        emc_pmacro_perbit_rfu1_ctrl4[5:0] => [23:18],
        emc_pmacro_perbit_rfu1_ctrl4[21:16] => [29:24], emc_pmacro_tx_sel_clk_src5[4:3] => [31:30],
    }
    SCRATCH196 {
        emc_dyn_self_ref_control[15:0] => [15:0], emc_dyn_self_ref_control[31:31] => [16:16],
        mc_emem_arb_refpb_bank_ctrl[6:0] => [23:17], mc_emem_arb_refpb_bank_ctrl[14:8] => [30:24],
        mc_emem_arb_refpb_bank_ctrl[31:31] => [31:31],
    }
    SCRATCH197 {
        emc_pmacro_cmd_pad_rx_ctrl[1:0] => [1:0], emc_pmacro_cmd_pad_rx_ctrl[5:4] => [3:2],
        emc_pmacro_cmd_pad_rx_ctrl[12:12] => [4:4], emc_pmacro_cmd_pad_rx_ctrl[19:15] => [9:5],
        emc_pmacro_cmd_pad_rx_ctrl[27:21] => [16:10], emc_pmacro_perbit_rfu1_ctrl5[5:0] => [22:17],
        emc_pmacro_perbit_rfu1_ctrl5[21:16] => [28:23], emc_pmacro_tx_sel_clk_src5[7:5] => [31:29],
    }
    SCRATCH198 {
        emc_pmacro_data_pad_rx_ctrl[1:0] => [1:0], emc_pmacro_data_pad_rx_ctrl[5:4] => [3:2],
        emc_pmacro_data_pad_rx_ctrl[12:12] => [4:4], emc_pmacro_data_pad_rx_ctrl[19:15] => [9:5],
        emc_pmacro_data_pad_rx_ctrl[27:21] => [16:10], emc_pmacro_tx_sel_clk_src5[10:8] => [19:17],
        emc_pmacro_tx_sel_clk_src5[26:16] => [30:20], emc_pmacro_cmd_pad_tx_ctrl[0:0] => [31:31],
    }
    SCRATCH199 {
        emc_refresh[15:0] => [15:0], emc_cmd_q[4:0] => [20:16], emc_cmd_q[10:8] => [23:21],
        emc_cmd_q[14:12] => [26:24], emc_cmd_q[28:24] => [31:27],
    }
    SCRATCH210 {
        emc_acpd_control[15:0] => [15:0], emc_auto_cal_vref_sel1[15:0] => [31:16],
    }
    SCRATCH211 {
        emc_pmacro_autocal_cfg0[3:0] => [3:0], emc_pmacro_autocal_cfg0[11:8] => [7:4],
        emc_pmacro_autocal_cfg0[19:16] => [11:8], emc_pmacro_autocal_cfg0[27:24] => [15:12],
        emc_pmacro_autocal_cfg1[3:0] => [19:16], emc_pmacro_autocal_cfg1[11:8] => [23:20],
        emc_pmacro_autocal_cfg1[19:16] => [27:24], emc_pmacro_autocal_cfg1[27:24] => [31:28],
    }
    SCRATCH212 {
        emc_pmacro_autocal_cfg2[3:0] => [3:0], emc_pmacro_autocal_cfg2[11:8] => [7:4],
        emc_pmacro_autocal_cfg2[19:16] => [11:8], emc_pmacro_autocal_cfg2[27:24] => [15:12],
        emc_xm2_comp_pad_ctrl3[5:0] => [21:16], emc_xm2_comp_pad_ctrl3[17:12] => [27:22],
        emc_xm2_comp_pad_ctrl3[23:20] => [31:28],
    }
    SCRATCH213 {
        emc_cfg_dig_dll_period[15:0] => [15:0], emc_pre_refresh_req_cnt[15:0] => [31:16],
    }
    SCRATCH214 {
        emc_pmacro_ddll_bypass[0:0] => [0:0], emc_pmacro_ddll_bypass[11:8] => [4:1],
        emc_pmacro_ddll_bypass[16:13] => [8:5], emc_pmacro_ddll_bypass[27:24] => [12:9],
        emc_pmacro_ddll_bypass[31:29] => [15:13], emc_pmacro_data_pi_ctrl[4:0] => [20:16],
        emc_pmacro_data_pi_ctrl[12:8] => [25:21], emc_pmacro_data_pi_ctrl[21:16] => [31:26],
    }
    SCRATCH215 {
        emc_pmacro_cmd_pi_ctrl[4:0] => [4:0], emc_pmacro_cmd_pi_ctrl[12:8] => [9:5],
        emc_pmacro_cmd_pi_ctrl[21:16] => [15:10],
    }
    SCRATCH216 {
        emc_pmacro_cmd_pad_tx_ctrl[6:5] => [1:0], emc_pmacro_cmd_pad_tx_ctrl[10:10] => [2:2],
        emc_pmacro_cmd_pad_tx_ctrl[16:15] => [4:3], emc_pmacro_cmd_pad_tx_ctrl[30:21] => [14:5],
        emc_pmacro_data_pad_tx_ctrl[0:0] => [15:15], emc_pmacro_data_pad_tx_ctrl[6:5] => [17:16],
        emc_pmacro_data_pad_tx_ctrl[10:10] => [18:18],
        emc_pmacro_data_pad_tx_ctrl[16:15] => [20:19],
        emc_pmacro_data_pad_tx_ctrl[30:21] => [30:21],
    }
    SCRATCH9 { emc_pin_gpio[1:0] => [31:30] }
    SCRATCH10 { emc_pin_gpio_en[1:0] => [31:30] }
    SCRATCH11 { emc_dev_select[1:0] => [31:30] }
    SCRATCH12 { emc_zcal_warm_cold_boot_enables[1:0] => [31:30] }
    SCRATCH13 { emc_cfg_dig_dll_period_warm_boot[1:0] => [31:30] }
    SCRATCH45 { emc_bct_spare13[31:0] => [31:0] }
    SCRATCH46 { emc_bct_spare12[31:0] => [31:0] }
    SCRATCH47 { emc_bct_spare7[31:0] => [31:0] }
    SCRATCH48 { emc_bct_spare6[31:0] => [31:0] }
    SCRATCH50 { emc_bct_spare5[31:0] => [31:0] }
    SCRATCH51 { emc_bct_spare4[31:0] => [31:0] }
    SCRATCH56 { emc_bct_spare3[31:0] => [31:0] }
    SCRATCH57 { emc_bct_spare2[31:0] => [31:0] }
    SCRATCH58 { emc_bct_spare1[31:0] => [31:0] }
    SCRATCH59 { emc_bct_spare0[31:0] => [31:0] }
    SCRATCH60 { emc_bct_spare9[31:0] => [31:0] }
    SCRATCH61 { emc_bct_spare8[31:0] => [31:0] }
    SCRATCH62 { boot_rom_patch_data[31:0] => [31:0] }
    SCRATCH63 { boot_rom_patch_control[31:0] => [31:0] }
    SCRATCH65 { mc_clken_override_all_warm_boot[0:0] => [31:31] }
    SCRATCH66 { emc_extra_refresh_num[2:0] => [31:29] }
    SCRATCH72 {
        pmc_io_dpd3_req_wait[2:0] => [30:28], emc_clken_override_all_warm_boot[0:0] => [31:31],
    }
    SCRATCH73 {
        memory_type[2:0] => [30:28], emc_mrs_warm_boot_enable[0:0] => [31:31],
    }
    SCRATCH74 {
        pmc_io_dpd4_req_wait[2:0] => [30:28], clear_clk2_mc1[0:0] => [31:31],
    }
    SCRATCH75 {
        emc_warm_boot_extra_mode_reg_write_enable[0:0] => [28:28],
        clk_rst_controller_pllm_misc2_override_enable[0:0] => [29:29],
        emc_dbg_write_mux[0:0] => [30:30], ahb_arbitration_xbar_ctrl_mem_init_done[0:0] => [31:31],
    }
    SCRATCH90 { emc_timing_control_wait[7:0] => [31:24] }
    SCRATCH91 { emc_zcal_warm_boot_wait[7:0] => [31:24] }
    SCRATCH92 { warm_boot_wait[7:0] => [31:24] }
    SCRATCH93 { emc_pin_program_wait[7:0] => [31:24] }
    SCRATCH114 { emc_auto_cal_wait[9:0] => [31:22] }
    SCRATCH215 { swizzle_rank_byte_encode[15:0] => [31:16] }
    SCRATCH5 {
        emc_mrw_lpddr2_zcal_warm_boot[23:16] => [7:0], emc_mrw_lpddr2_zcal_warm_boot[7:0] => [15:8],
        emc_warm_boot_mrw_extra[23:16] => [23:16], emc_warm_boot_mrw_extra[7:0] => [31:24],
    }
    SCRATCH6 {
        emc_mrw_lpddr2_zcal_warm_boot[31:30] => [1:0], emc_warm_boot_mrw_extra[31:30] => [3:2],
        emc_mrw_lpddr2_zcal_warm_boot[27:26] => [5:4], emc_warm_boot_mrw_extra[27:26] => [7:6],
    }
    SCRATCH8 {
        emc_mrw6[27:0] => [27:0], emc_mrw6[31:30] => [29:28],
    }
    SCRATCH9 {
        emc_mrw8[27:0] => [27:0], emc_mrw8[31:30] => [29:28],
    }
    SCRATCH10 {
        emc_mrw9[27:0] => [27:0], emc_mrw9[31:30] => [29:28],
    }
    SCRATCH11 {
        emc_mrw10[27:0] => [27:0], emc_mrw10[31:30] => [29:28],
    }
    SCRATCH12 {
        emc_mrw12[27:0] => [27:0], emc_mrw12[31:30] => [29:28],
    }
    SCRATCH13 {
        emc_mrw13[27:0] => [27:0], emc_mrw13[31:30] => [29:28],
    }
    SCRATCH14 {
        emc_mrw14[27:0] => [27:0], emc_mrw14[31:30] => [29:28],
    }
    SCRATCH15 {
        emc_mrw1[7:0] => [7:0], emc_mrw1[23:16] => [15:8], emc_mrw1[27:26] => [17:16],
        emc_mrw1[31:30] => [19:18],
    }
    SCRATCH16 {
        emc_warm_boot_mrw_extra[7:0] => [7:0], emc_warm_boot_mrw_extra[23:16] => [15:8],
        emc_warm_boot_mrw_extra[27:26] => [17:16], emc_warm_boot_mrw_extra[31:30] => [19:18],
    }
    SCRATCH17 {
        emc_mrw2[7:0] => [7:0], emc_mrw2[23:16] => [15:8], emc_mrw2[27:26] => [17:16],
        emc_mrw2[31:30] => [19:18],
    }
    SCRATCH18 {
        emc_mrw3[7:0] => [7:0], emc_mrw3[23:16] => [15:8], emc_mrw3[27:26] => [17:16],
        emc_mrw3[31:30] => [19:18],
    }
    SCRATCH19 {
        emc_mrw4[7:0] => [7:0], emc_mrw4[23:16] => [15:8], emc_mrw4[27:26] => [17:16],
        emc_mrw4[31:30] => [19:18],
    }
    SECURE_SCRATCH8 { emc_cmd_mapping_byte[31:0] => [31:0] }
    SECURE_SCRATCH9 { emc_pmacro_brick_mapping0[31:0] => [31:0] }
    SECURE_SCRATCH10 { emc_pmacro_brick_mapping1[31:0] => [31:0] }
    SECURE_SCRATCH11 { emc_pmacro_brick_mapping2[31:0] => [31:0] }
    SECURE_SCRATCH12 { mc_video_protect_gpu_override0[31:0] => [31:0] }
    SECURE_SCRATCH13 {
        emc_cmd_mapping_cmd0_0[6:0] => [6:0], emc_cmd_mapping_cmd0_0[14:8] => [13:7],
        emc_cmd_mapping_cmd0_0[22:16] => [20:14], emc_cmd_mapping_cmd0_0[30:24] => [27:21],
        mc_untranslated_region_check[0:0] => [28:28], mc_untranslated_region_check[9:8] => [30:29],
        emc_adr_cfg[0:0] => [31:31],
    }
    SECURE_SCRATCH14 {
        emc_cmd_mapping_cmd0_1[6:0] => [6:0], emc_cmd_mapping_cmd0_1[14:8] => [13:7],
        emc_cmd_mapping_cmd0_1[22:16] => [20:14], emc_cmd_mapping_cmd0_1[30:24] => [27:21],
        mc_video_protect_bom_adr_hi[1:0] => [29:28], mc_video_protect_write_access[1:0] => [31:30],
    }
    SECURE_SCRATCH15 {
        emc_cmd_mapping_cmd1_0[6:0] => [6:0], emc_cmd_mapping_cmd1_0[14:8] => [13:7],
        emc_cmd_mapping_cmd1_0[22:16] => [20:14], emc_cmd_mapping_cmd1_0[30:24] => [27:21],
        mc_sec_carveout_adr_hi[1:0] => [29:28], mc_mts_carveout_adr_hi[1:0] => [31:30],
    }
    SECURE_SCRATCH16 {
        emc_cmd_mapping_cmd1_1[6:0] => [6:0], emc_cmd_mapping_cmd1_1[14:8] => [13:7],
        emc_cmd_mapping_cmd1_1[22:16] => [20:14], emc_cmd_mapping_cmd1_1[30:24] => [27:21],
        mc_generalized_carveout5_bom_hi[1:0] => [29:28],
        mc_generalized_carveout3_bom_hi[1:0] => [31:30],
    }
    SECURE_SCRATCH17 {
        emc_cmd_mapping_cmd2_0[6:0] => [6:0], emc_cmd_mapping_cmd2_0[14:8] => [13:7],
        emc_cmd_mapping_cmd2_0[22:16] => [20:14], emc_cmd_mapping_cmd2_0[30:24] => [27:21],
        mc_generalized_carveout2_bom_hi[1:0] => [29:28],
        mc_generalized_carveout4_bom_hi[1:0] => [31:30],
    }
    SECURE_SCRATCH18 {
        emc_cmd_mapping_cmd2_1[6:0] => [6:0], emc_cmd_mapping_cmd2_1[14:8] => [13:7],
        emc_cmd_mapping_cmd2_1[22:16] => [20:14], emc_cmd_mapping_cmd2_1[30:24] => [27:21],
        mc_generalized_carveout1_bom_hi[1:0] => [29:28], emc_fbio_spare[1:1] => [30:30],
        emc_fbio_cfg8[15:15] => [31:31],
    }
    SECURE_SCRATCH19 {
        emc_cmd_mapping_cmd3_0[6:0] => [6:0], emc_cmd_mapping_cmd3_0[14:8] => [13:7],
        emc_cmd_mapping_cmd3_0[22:16] => [20:14], emc_cmd_mapping_cmd3_0[30:24] => [27:21],
        mc_emem_adr_cfg[0:0] => [28:28], mc_sec_carveout_protect_write_access[0:0] => [29:29],
        mc_mts_carveout_reg_ctrl[0:0] => [30:30], mc_video_protect_vpr_override[0:0] => [31:31],
    }
    SECURE_SCRATCH20 {
        emc_cmd_mapping_cmd3_1[6:0] => [6:0], emc_cmd_mapping_cmd3_1[14:8] => [13:7],
        emc_cmd_mapping_cmd3_1[22:16] => [20:14], emc_cmd_mapping_cmd3_1[30:24] => [27:21],
        mc_generalized_carveout2_cfg0[6:3] => [31:28],
    }
    SECURE_SCRATCH39 {
        mc_generalized_carveout4_cfg0[26:0] => [26:0],
        mc_generalized_carveout2_cfg0[10:7] => [30:27],
        mc_video_protect_vpr_override[1:1] => [31:31],
    }
    SECURE_SCRATCH40 {
        mc_generalized_carveout5_cfg0[26:0] => [26:0],
        mc_generalized_carveout2_cfg0[17:14] => [30:27],
        mc_video_protect_vpr_override[2:2] => [31:31],
    }
    SECURE_SCRATCH41 {
        emc_cmd_mapping_cmd0_2[6:0] => [6:0], emc_cmd_mapping_cmd0_2[14:8] => [13:7],
        emc_cmd_mapping_cmd0_2[22:16] => [20:14], emc_cmd_mapping_cmd0_2[27:24] => [24:21],
        mc_generalized_carveout2_cfg0[21:18] => [28:25],
        mc_generalized_carveout2_cfg0[13:11] => [31:29],
    }
    SECURE_SCRATCH42 {
        emc_cmd_mapping_cmd1_2[6:0] => [6:0], emc_cmd_mapping_cmd1_2[14:8] => [13:7],
        emc_cmd_mapping_cmd1_2[22:16] => [20:14], emc_cmd_mapping_cmd1_2[27:24] => [24:21],
        mc_generalized_carveout1_cfg0[6:3] => [28:25],
        mc_generalized_carveout1_cfg0[13:11] => [31:29],
    }
    SECURE_SCRATCH43 {
        emc_cmd_mapping_cmd2_2[6:0] => [6:0], emc_cmd_mapping_cmd2_2[14:8] => [13:7],
        emc_cmd_mapping_cmd2_2[22:16] => [20:14], emc_cmd_mapping_cmd2_2[27:24] => [24:21],
        mc_generalized_carveout1_cfg0[10:7] => [28:25],
        mc_generalized_carveout3_cfg0[13:11] => [31:29],
    }
    SECURE_SCRATCH44 {
        emc_cmd_mapping_cmd3_2[6:0] => [6:0], emc_cmd_mapping_cmd3_2[14:8] => [13:7],
        emc_cmd_mapping_cmd3_2[22:16] => [20:14], emc_cmd_mapping_cmd3_2[27:24] => [24:21],
        mc_generalized_carveout1_cfg0[17:14] => [28:25],
        mc_video_protect_vpr_override[3:3] => [29:29],
        mc_video_protect_vpr_override[7:6] => [31:30],
    }
    SECURE_SCRATCH45 {
        mc_emem_adr_cfg_channel_mask[31:9] => [22:0], mc_emem_adr_cfg_dev0[2:0] => [25:23],
        mc_emem_adr_cfg_dev0[9:8] => [27:26], mc_emem_adr_cfg_dev0[19:16] => [31:28],
    }
    SECURE_SCRATCH46 {
        mc_emem_adr_cfg_bank_mask0[31:10] => [21:0], mc_emem_adr_cfg_dev1[2:0] => [24:22],
        mc_emem_adr_cfg_dev1[9:8] => [26:25], mc_emem_adr_cfg_dev1[19:16] => [30:27],
        mc_video_protect_vpr_override[8:8] => [31:31],
    }
    SECURE_SCRATCH47 {
        mc_emem_adr_cfg_bank_mask1[31:10] => [21:0],
        mc_generalized_carveout1_cfg0[21:18] => [25:22],
        mc_generalized_carveout3_cfg0[6:3] => [29:26],
        mc_video_protect_vpr_override[9:9] => [30:30],
        mc_video_protect_vpr_override[11:11] => [31:31],
    }
    SECURE_SCRATCH48 {
        mc_emem_adr_cfg_bank_mask2[31:10] => [21:0], mc_generalized_carveout3_cfg0[10:7] => [25:22],
        mc_generalized_carveout3_cfg0[17:14] => [29:26],
        mc_video_protect_vpr_override[15:14] => [31:30],
    }
    SECURE_SCRATCH49 {
        mc_video_protect_gpu_override1[15:0] => [15:0], mc_emem_cfg[13:0] => [29:16],
        mc_emem_cfg[31:31] => [30:30], mc_video_protect_vpr_override[17:17] => [31:31],
    }
    SECURE_SCRATCH50 {
        mc_generalized_carveout3_bom[31:17] => [14:0],
        mc_generalized_carveout1_bom[31:17] => [29:15],
        mc_video_protect_vpr_override[19:18] => [31:30],
    }
    SECURE_SCRATCH51 {
        mc_generalized_carveout4_bom[31:17] => [14:0],
        mc_generalized_carveout2_bom[31:17] => [29:15],
        mc_video_protect_vpr_override[21:20] => [31:30],
    }
    SECURE_SCRATCH52 {
        mc_generalized_carveout5_bom[31:17] => [14:0], mc_video_protect_bom[31:20] => [26:15],
        mc_generalized_carveout3_cfg0[21:18] => [30:27],
        mc_video_protect_vpr_override[22:22] => [31:31],
    }
    SECURE_SCRATCH53 {
        mc_video_protect_size_mb[11:0] => [11:0], mc_sec_carveout_bom[31:20] => [23:12],
        mc_video_protect_vpr_override[23:23] => [24:24],
        mc_video_protect_vpr_override[26:26] => [25:25],
        mc_video_protect_vpr_override[31:29] => [28:26],
        mc_video_protect_vpr_override1[1:0] => [30:29],
        mc_video_protect_vpr_override1[4:4] => [31:31],
    }
    SECURE_SCRATCH54 {
        mc_sec_carveout_size_mb[11:0] => [11:0], mc_mts_carveout_bom[31:20] => [23:12],
        mc_video_protect_vpr_override1[12:5] => [31:24],
    }
    SECURE_SCRATCH55 {
        mc_mts_carveout_size_mb[11:0] => [11:0],
        mc_generalized_carveout4_size128kb[11:0] => [23:12],
        mc_video_protect_vpr_override1[16:13] => [27:24],
        mc_video_protect_vpr_override1[26:25] => [29:28],
        mc_generalized_carveout2_cfg0[1:0] => [31:30],
    }
    SECURE_SCRATCH56 {
        mc_generalized_carveout3_size128kb[11:0] => [11:0],
        mc_generalized_carveout2_size128kb[11:0] => [23:12],
        mc_generalized_carveout2_cfg0[2:2] => [24:24],
        mc_generalized_carveout2_cfg0[26:22] => [29:25],
        mc_generalized_carveout1_cfg0[1:0] => [31:30],
    }
    SECURE_SCRATCH57 {
        mc_generalized_carveout1_size128kb[11:0] => [11:0],
        mc_generalized_carveout5_size128kb[11:0] => [23:12],
        mc_generalized_carveout1_cfg0[2:2] => [24:24],
        mc_generalized_carveout1_cfg0[26:22] => [29:25],
        mc_generalized_carveout3_cfg0[1:0] => [31:30],
    }
    SECURE_SCRATCH58 {
        mc_generalized_carveout3_cfg0[2:2] => [0:0], mc_generalized_carveout3_cfg0[26:22] => [5:1],
    }
    SECURE_SCRATCH59 { mc_generalized_carveout1_access0[31:0] => [31:0] }
    SECURE_SCRATCH60 { mc_generalized_carveout1_access1[31:0] => [31:0] }
    SECURE_SCRATCH61 { mc_generalized_carveout1_access2[31:0] => [31:0] }
    SECURE_SCRATCH62 { mc_generalized_carveout1_access3[31:0] => [31:0] }
    SECURE_SCRATCH63 { mc_generalized_carveout1_access4[31:0] => [31:0] }
    SECURE_SCRATCH64 { mc_generalized_carveout2_access0[31:0] => [31:0] }
    SECURE_SCRATCH65 { mc_generalized_carveout2_access1[31:0] => [31:0] }
    SECURE_SCRATCH66 { mc_generalized_carveout2_access2[31:0] => [31:0] }
    SECURE_SCRATCH67 { mc_generalized_carveout2_access3[31:0] => [31:0] }
    SECURE_SCRATCH68 { mc_generalized_carveout2_access4[31:0] => [31:0] }
    SECURE_SCRATCH69 { mc_generalized_carveout3_access0[31:0] => [31:0] }
    SECURE_SCRATCH70 { mc_generalized_carveout3_access1[31:0] => [31:0] }
    SECURE_SCRATCH71 { mc_generalized_carveout3_access2[31:0] => [31:0] }
    SECURE_SCRATCH72 { mc_generalized_carveout3_access3[31:0] => [31:0] }
    SECURE_SCRATCH73 { mc_generalized_carveout3_access4[31:0] => [31:0] }
    SECURE_SCRATCH74 { mc_generalized_carveout4_access0[31:0] => [31:0] }
    SECURE_SCRATCH75 { mc_generalized_carveout4_access1[31:0] => [31:0] }
    SECURE_SCRATCH76 { mc_generalized_carveout4_access2[31:0] => [31:0] }
    SECURE_SCRATCH77 { mc_generalized_carveout4_access3[31:0] => [31:0] }
    SECURE_SCRATCH78 { mc_generalized_carveout4_access4[31:0] => [31:0] }
    SECURE_SCRATCH79 { mc_generalized_carveout5_access0[31:0] => [31:0] }
    SECURE_SCRATCH80 { mc_generalized_carveout5_access1[31:0] => [31:0] }
    SECURE_SCRATCH81 { mc_generalized_carveout5_access2[31:0] => [31:0] }
    SECURE_SCRATCH82 { mc_generalized_carveout5_access3[31:0] => [31:0] }
    SECURE_SCRATCH84 { mc_generalized_carveout1_force_internal_access0[31:0] => [31:0] }
    SECURE_SCRATCH85 { mc_generalized_carveout1_force_internal_access1[31:0] => [31:0] }
    SECURE_SCRATCH86 { mc_generalized_carveout1_force_internal_access2[31:0] => [31:0] }
    SECURE_SCRATCH87 { mc_generalized_carveout1_force_internal_access3[31:0] => [31:0] }
    SECURE_SCRATCH88 { mc_generalized_carveout1_force_internal_access4[31:0] => [31:0] }
    SECURE_SCRATCH89 { mc_generalized_carveout2_force_internal_access0[31:0] => [31:0] }
    SECURE_SCRATCH90 { mc_generalized_carveout2_force_internal_access1[31:0] => [31:0] }
    SECURE_SCRATCH91 { mc_generalized_carveout2_force_internal_access2[31:0] => [31:0] }
    SECURE_SCRATCH92 { mc_generalized_carveout2_force_internal_access3[31:0] => [31:0] }
    SECURE_SCRATCH93 { mc_generalized_carveout2_force_internal_access4[31:0] => [31:0] }
    SECURE_SCRATCH94 { mc_generalized_carveout3_force_internal_access0[31:0] => [31:0] }
    SECURE_SCRATCH95 { mc_generalized_carveout3_force_internal_access1[31:0] => [31:0] }
    SECURE_SCRATCH96 { mc_generalized_carveout3_force_internal_access2[31:0] => [31:0] }
    SECURE_SCRATCH97 { mc_generalized_carveout3_force_internal_access3[31:0] => [31:0] }
    SECURE_SCRATCH98 { mc_generalized_carveout3_force_internal_access4[31:0] => [31:0] }
    SECURE_SCRATCH99 { mc_generalized_carveout4_force_internal_access0[31:0] => [31:0] }
    SECURE_SCRATCH100 { mc_generalized_carveout4_force_internal_access1[31:0] => [31:0] }
    SECURE_SCRATCH101 { mc_generalized_carveout4_force_internal_access2[31:0] => [31:0] }
    SECURE_SCRATCH102 { mc_generalized_carveout4_force_internal_access3[31:0] => [31:0] }
    SECURE_SCRATCH103 { mc_generalized_carveout4_force_internal_access4[31:0] => [31:0] }
    SECURE_SCRATCH104 { mc_generalized_carveout5_force_internal_access0[31:0] => [31:0] }
    SECURE_SCRATCH105 { mc_generalized_carveout5_force_internal_access1[31:0] => [31:0] }
    SECURE_SCRATCH106 { mc_generalized_carveout5_force_internal_access2[31:0] => [31:0] }
    SECURE_SCRATCH107 { mc_generalized_carveout5_force_internal_access3[31:0] => [31:0] }
};
