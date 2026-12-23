// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The serial interface to the display.
//!
//! Upstream's names have a `DSI_` prefix.

use ams_reg::registers;

registers! {
    /// The serial interface to the display.
    pub block Dsi: 0x1000;

    INCR_SYNCPT_CNTRL = 0x0004;
    RD_DATA = 0x0024;
    WR_DATA = 0x0028;
    POWER_CONTROL = 0x002C;
    INT_ENABLE = 0x0030;
    INT_STATUS = 0x0034;
    INT_MASK = 0x0038;
    HOST_CONTROL = 0x003C;
    CONTROL = 0x0040;
    SOL_DELAY = 0x0044;
    MAX_THRESHOLD = 0x0048;
    TRIGGER = 0x004C;
    TX_CRC = 0x0050;
    STATUS = 0x0054;
    INIT_SEQ_CONTROL = 0x0068;
    INIT_SEQ_DATA_0 = 0x006C;
    INIT_SEQ_DATA_1 = 0x0070;
    INIT_SEQ_DATA_2 = 0x0074;
    INIT_SEQ_DATA_3 = 0x0078;
    PKT_SEQ_0_LO = 0x008C;
    PKT_SEQ_0_HI = 0x0090;
    PKT_SEQ_1_LO = 0x0094;
    PKT_SEQ_1_HI = 0x0098;
    PKT_SEQ_2_LO = 0x009C;
    PKT_SEQ_2_HI = 0x00A0;
    PKT_SEQ_3_LO = 0x00A4;
    PKT_SEQ_3_HI = 0x00A8;
    PKT_SEQ_4_LO = 0x00AC;
    PKT_SEQ_4_HI = 0x00B0;
    PKT_SEQ_5_LO = 0x00B4;
    PKT_SEQ_5_HI = 0x00B8;
    DCS_CMDS = 0x00CC;
    PKT_LEN_0_1 = 0x00D0;
    PKT_LEN_2_3 = 0x00D4;
    PKT_LEN_4_5 = 0x00D8;
    PKT_LEN_6_7 = 0x00DC;
    PHY_TIMING_0 = 0x00F0;
    PHY_TIMING_1 = 0x00F4;
    PHY_TIMING_2 = 0x00F8;
    BTA_TIMING = 0x00FC;
    TIMEOUT_0 = 0x0110;
    TIMEOUT_1 = 0x0114;
    TO_TALLY = 0x0118;
    PAD_CONTROL_0 = 0x012C;
    PAD_CONTROL_CD = 0x0130;
    VIDEO_MODE_CONTROL = 0x0138;
    PAD_CONTROL_1 = 0x013C;
    PAD_CONTROL_2 = 0x0140;
    PAD_CONTROL_3 = 0x0144;
    PAD_CONTROL_4 = 0x0148;
    PAD_CONTROL_5_MARIKO = 0x014C;
    PAD_CONTROL_6_MARIKO = 0x0150;
    PAD_CONTROL_7_MARIKO = 0x0154;
    INIT_SEQ_DATA_15 = 0x017C;
    INIT_SEQ_DATA_15_MARIKO = 0x0188;
}

pub const POWER_CONTROL_ENABLE: u32 = 1;
pub const HOST_CONTROL_FIFO_RESET: u32 = 1 << 21;
pub const HOST_CONTROL_CRC_RESET: u32 = 1 << 20;
pub const HOST_CONTROL_TX_TRIG_SOL: u32 = 0;
pub const HOST_CONTROL_TX_TRIG_FIFO: u32 = 1 << 12;
pub const HOST_CONTROL_TX_TRIG_HOST: u32 = 2 << 12;
pub const HOST_CONTROL_RAW: u32 = 1 << 6;
pub const HOST_CONTROL_HS: u32 = 1 << 5;
pub const HOST_CONTROL_FIFO_SEL: u32 = 1 << 4;
pub const HOST_CONTROL_IMM_BTA: u32 = 1 << 3;
pub const HOST_CONTROL_PKT_BTA: u32 = 1 << 2;
pub const HOST_CONTROL_CS: u32 = 1 << 1;
pub const HOST_CONTROL_ECC: u32 = 1;
pub const CONTROL_HS_CLK_CTRL: u32 = 1 << 20;
pub const fn control_channel(c: u32) -> u32 {
    (c & 0x3) << 16
}
pub const fn control_format(f: u32) -> u32 {
    (f & 0x3) << 12
}
pub const fn control_tx_trig(x: u32) -> u32 {
    (x & 0x3) << 8
}
pub const fn control_lanes(n: u32) -> u32 {
    (n & 0x3) << 4
}
pub const CONTROL_DCS_ENABLE: u32 = 1 << 3;
pub const fn control_source(s: u32) -> u32 {
    (s & 0x1) << 2
}
pub const CONTROL_VIDEO_ENABLE: u32 = 1 << 1;
pub const CONTROL_HOST_ENABLE: u32 = 1;
pub const TRIGGER_HOST: u32 = 1 << 1;
pub const TRIGGER_VIDEO: u32 = 1;
pub const fn timeout_lrx(x: u32) -> u32 {
    (x & 0xFFFF) << 16
}
pub const fn timeout_htx(x: u32) -> u32 {
    x & 0xFFFF
}
pub const fn timeout_pr(x: u32) -> u32 {
    (x & 0xFFFF) << 16
}
pub const fn timeout_ta(x: u32) -> u32 {
    x & 0xFFFF
}
pub const PAD_CONTROL_VS1_PULLDN_CLK: u32 = 1 << 24;
pub const fn pad_control_vs1_pulldn(x: u32) -> u32 {
    (x & 0xF) << 16
}
pub const PAD_CONTROL_VS1_PDIO_CLK: u32 = 1 << 8;
pub const fn pad_control_vs1_pdio(x: u32) -> u32 {
    x & 0xF
}
pub const fn pad_preemp_pd_clk(x: u32) -> u32 {
    (x & 0x3) << 12
}
pub const fn pad_preemp_pu_clk(x: u32) -> u32 {
    (x & 0x3) << 8
}
pub const fn pad_preemp_pd(x: u32) -> u32 {
    (x & 0x3) << 4
}
pub const fn pad_preemp_pu(x: u32) -> u32 {
    x & 0x3
}
