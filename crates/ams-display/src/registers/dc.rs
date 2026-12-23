// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The display controller.
//!
//! Upstream's names have a `DC_` prefix.

use ams_reg::registers;

registers! {
    /// The display controller.
    pub block Dc: 0x3000;

    CMD_GENERAL_INCR_SYNCPT = 0x0000;
    CMD_GENERAL_INCR_SYNCPT_CNTRL = 0x0004;
    CMD_CONT_SYNCPT_VSYNC = 0x00A0;
    CMD_DISPLAY_COMMAND_OPTION0 = 0x00C4;
    CMD_DISPLAY_COMMAND = 0x00C8;
    CMD_DISPLAY_POWER_CONTROL = 0x00D8;
    CMD_INT_STATUS = 0x00DC;
    CMD_INT_MASK = 0x00E0;
    CMD_INT_ENABLE = 0x00E4;
    CMD_STATE_ACCESS = 0x0100;
    CMD_STATE_CONTROL = 0x0104;
    CMD_DISPLAY_WINDOW_HEADER = 0x0108;
    CMD_REG_ACT_CONTROL = 0x010C;
    COM_CRC_CONTROL = 0x0C00;
    COM_PIN_OUTPUT_ENABLE = 0x0C08;
    COM_PIN_OUTPUT_POLARITY = 0x0C18;
    COM_DSC_TOP_CTL = 0x0CF8;
    DISP_DISP_WIN_OPTIONS = 0x1008;
    DISP_DISP_MEM_HIGH_PRIORITY = 0x100C;
    DISP_DISP_MEM_HIGH_PRIORITY_TIMER = 0x1010;
    DISP_DISP_TIMING_OPTIONS = 0x1014;
    DISP_REF_TO_SYNC = 0x1018;
    DISP_SYNC_WIDTH = 0x101C;
    DISP_BACK_PORCH = 0x1020;
    DISP_ACTIVE = 0x1024;
    DISP_FRONT_PORCH = 0x1028;
    DISP_DISP_CLOCK_CONTROL = 0x10B8;
    DISP_DISP_INTERFACE_CONTROL = 0x10BC;
    DISP_DISP_COLOR_CONTROL = 0x10C0;
    DISP_SHIFT_CLOCK_OPTIONS = 0x10C4;
    DISP_DATA_ENABLE_OPTIONS = 0x10C8;
    DISP_DC_MCCIF_FIFOCTRL = 0x1200;
    DISP_SD_BL_PARAMETERS = 0x135C;
    DISP_SD_BL_CONTROL = 0x1370;
    DISP_BLEND_BACKGROUND_COLOR = 0x1390;
    WIN_CSC_YOF = 0x1844;
    WIN_CSC_KYRGB = 0x1848;
    WIN_CSC_KUR = 0x184C;
    WIN_CSC_KVR = 0x1850;
    WIN_CSC_KUG = 0x1854;
    WIN_CSC_KVG = 0x1858;
    WIN_CSC_KUB = 0x185C;
    WIN_CSC_KVB = 0x1860;
    WIN_WIN_OPTIONS = 0x1C00;
    WIN_BUFFER_CONTROL = 0x1C08;
    WIN_COLOR_DEPTH = 0x1C0C;
    WIN_POSITION = 0x1C10;
    WIN_SIZE = 0x1C14;
    WIN_PRESCALED_SIZE = 0x1C18;
    WIN_H_INITIAL_DDA = 0x1C1C;
    WIN_V_INITIAL_DDA = 0x1C20;
    WIN_DDA_INC = 0x1C24;
    WIN_LINE_STRIDE = 0x1C28;
    WIN_DV_CONTROL = 0x1C38;
    WIN_BLEND_LAYER_CONTROL = 0x1C58;
    WINBUF_START_ADDR = 0x2000;
    WINBUF_ADDR_H_OFFSET = 0x2018;
    WINBUF_ADDR_V_OFFSET = 0x2020;
    WINBUF_SURFACE_KIND = 0x202C;
    WIN_AD_WIN_OPTIONS = 0x2E00;
}

pub const SYNCPT_CNTRL_NO_STALL: u32 = 1 << 8;
pub const SYNCPT_CNTRL_SOFT_RESET: u32 = 1;
pub const SYNCPT_VSYNC_ENABLE: u32 = 1 << 8;
pub const DISP_CTRL_MODE_STOP: u32 = 0;
pub const DISP_CTRL_MODE_C_DISPLAY: u32 = 1 << 5;
pub const DISP_CTRL_MODE_NC_DISPLAY: u32 = 2 << 5;
pub const DISP_CTRL_MODE_MASK: u32 = 3 << 5;
pub const PW0_ENABLE: u32 = 1;
pub const PW1_ENABLE: u32 = 1 << 2;
pub const PW2_ENABLE: u32 = 1 << 4;
pub const PW3_ENABLE: u32 = 1 << 6;
pub const PW4_ENABLE: u32 = 1 << 8;
pub const PM0_ENABLE: u32 = 1 << 16;
pub const PM1_ENABLE: u32 = 1 << 18;
pub const READ_MUX: u32 = 1;
pub const WRITE_MUX: u32 = 1 << 2;
pub const GENERAL_ACT_REQ: u32 = 1;
pub const WIN_A_ACT_REQ: u32 = 1 << 1;
pub const WIN_B_ACT_REQ: u32 = 1 << 2;
pub const WIN_C_ACT_REQ: u32 = 1 << 3;
pub const CURSOR_ACT_REQ: u32 = 1 << 7;
pub const GENERAL_UPDATE: u32 = 1 << 8;
pub const WIN_A_UPDATE: u32 = 1 << 9;
pub const WIN_B_UPDATE: u32 = 1 << 10;
pub const WIN_C_UPDATE: u32 = 1 << 11;
pub const CURSOR_UPDATE: u32 = 1 << 15;
pub const NC_HOST_TRIG: u32 = 1 << 24;
pub const WINDOW_A_SELECT: u32 = 1 << 4;
pub const WINDOW_B_SELECT: u32 = 1 << 5;
pub const WINDOW_C_SELECT: u32 = 1 << 6;
pub const HDMI_ENABLE: u32 = 1 << 30;
pub const DSI_ENABLE: u32 = 1 << 29;
pub const SOR1_TIMING_CYA: u32 = 1 << 27;
pub const SOR1_ENABLE: u32 = 1 << 26;
pub const SOR_ENABLE: u32 = 1 << 25;
pub const CURSOR_ENABLE: u32 = 1 << 16;
pub const PIXEL_CLK_DIVIDER_PCD1: u32 = 0;
pub const PIXEL_CLK_DIVIDER_PCD1H: u32 = 1 << 8;
pub const PIXEL_CLK_DIVIDER_PCD2: u32 = 2 << 8;
pub const PIXEL_CLK_DIVIDER_PCD3: u32 = 3 << 8;
pub const PIXEL_CLK_DIVIDER_PCD4: u32 = 4 << 8;
pub const PIXEL_CLK_DIVIDER_PCD6: u32 = 5 << 8;
pub const PIXEL_CLK_DIVIDER_PCD8: u32 = 6 << 8;
pub const PIXEL_CLK_DIVIDER_PCD9: u32 = 7 << 8;
pub const PIXEL_CLK_DIVIDER_PCD12: u32 = 8 << 8;
pub const PIXEL_CLK_DIVIDER_PCD16: u32 = 9 << 8;
pub const PIXEL_CLK_DIVIDER_PCD18: u32 = 10 << 8;
pub const PIXEL_CLK_DIVIDER_PCD24: u32 = 11 << 8;
pub const PIXEL_CLK_DIVIDER_PCD13: u32 = 12 << 8;
pub const fn shift_clk_divider(x: u32) -> u32 {
    x & 0xFF
}
pub const DISP_DATA_FORMAT_DF1P1C: u32 = 0;
pub const DISP_DATA_FORMAT_DF1P2C24B: u32 = 1;
pub const DISP_DATA_FORMAT_DF1P2C18B: u32 = 2;
pub const DISP_DATA_FORMAT_DF1P2C16B: u32 = 3;
pub const DISP_DATA_FORMAT_DF2S: u32 = 4;
pub const DISP_DATA_FORMAT_DF3S: u32 = 5;
pub const DISP_DATA_FORMAT_DFSPI: u32 = 6;
pub const DISP_DATA_FORMAT_DF1P3C24B: u32 = 7;
pub const DISP_DATA_FORMAT_DF1P3C18B: u32 = 8;
pub const DISP_ALIGNMENT_MSB: u32 = 0;
pub const DISP_ALIGNMENT_LSB: u32 = 1 << 8;
pub const DISP_ORDER_RED_BLUE: u32 = 0;
pub const DISP_ORDER_BLUE_RED: u32 = 1 << 9;
pub const DITHER_CONTROL_MASK: u32 = 3 << 8;
pub const DITHER_CONTROL_DISABLE: u32 = 0;
pub const DITHER_CONTROL_ORDERED: u32 = 2 << 8;
pub const DITHER_CONTROL_ERRDIFF: u32 = 3 << 8;
pub const BASE_COLOR_SIZE_MASK: u32 = 0xF;
pub const BASE_COLOR_SIZE_666: u32 = 0;
pub const BASE_COLOR_SIZE_111: u32 = 1;
pub const BASE_COLOR_SIZE_222: u32 = 2;
pub const BASE_COLOR_SIZE_333: u32 = 3;
pub const BASE_COLOR_SIZE_444: u32 = 4;
pub const BASE_COLOR_SIZE_555: u32 = 5;
pub const BASE_COLOR_SIZE_565: u32 = 6;
pub const BASE_COLOR_SIZE_332: u32 = 7;
pub const BASE_COLOR_SIZE_888: u32 = 8;
pub const SC1_H_QUALIFIER_NONE: u32 = 1 << 16;
pub const SC0_H_QUALIFIER_NONE: u32 = 1;
pub const DE_SELECT_ACTIVE_BLANK: u32 = 0;
pub const DE_SELECT_ACTIVE: u32 = 1;
pub const DE_SELECT_ACTIVE_IS: u32 = 2;
pub const DE_CONTROL_ONECLK: u32 = 0;
pub const DE_CONTROL_NORMAL: u32 = 1 << 2;
pub const DE_CONTROL_EARLY_EXT: u32 = 2 << 2;
pub const DE_CONTROL_EARLY: u32 = 3 << 2;
pub const DE_CONTROL_ACTIVE_BLANK: u32 = 4 << 2;
pub const H_DIRECTION: u32 = 1;
pub const V_DIRECTION: u32 = 1 << 2;
pub const SCAN_COLUMN: u32 = 1 << 4;
pub const COLOR_EXPAND: u32 = 1 << 6;
pub const CSC_ENABLE: u32 = 1 << 18;
pub const WIN_ENABLE: u32 = 1 << 30;
pub const WIN_COLOR_DEPTH_P1: u32 = 0;
pub const WIN_COLOR_DEPTH_P2: u32 = 1;
pub const WIN_COLOR_DEPTH_P4: u32 = 2;
pub const WIN_COLOR_DEPTH_P8: u32 = 3;
pub const WIN_COLOR_DEPTH_B4G4R4A4: u32 = 4;
pub const WIN_COLOR_DEPTH_B5G5R5A: u32 = 5;
pub const WIN_COLOR_DEPTH_B5G6R5: u32 = 6;
pub const WIN_COLOR_DEPTH_AB5G5R5: u32 = 7;
pub const WIN_COLOR_DEPTH_B8G8R8A8: u32 = 0xC;
pub const WIN_COLOR_DEPTH_R8G8B8A8: u32 = 0xD;
pub const WIN_COLOR_DEPTH_B6X2G6X2R6X2A8: u32 = 0xE;
pub const WIN_COLOR_DEPTH_R6X2G6X2B6X2A8: u32 = 0xF;
pub const WIN_COLOR_DEPTH_YCBCR422: u32 = 0x10;
pub const WIN_COLOR_DEPTH_YUV422: u32 = 0x11;
pub const WIN_COLOR_DEPTH_YCBCR420P: u32 = 0x12;
pub const WIN_COLOR_DEPTH_YUV420P: u32 = 0x13;
pub const WIN_COLOR_DEPTH_YCBCR422P: u32 = 0x14;
pub const WIN_COLOR_DEPTH_YUV422P: u32 = 0x15;
pub const WIN_COLOR_DEPTH_YCBCR422R: u32 = 0x16;
pub const WIN_COLOR_DEPTH_YUV422R: u32 = 0x17;
pub const WIN_COLOR_DEPTH_YCBCR422RA: u32 = 0x18;
pub const WIN_COLOR_DEPTH_YUV422RA: u32 = 0x19;
pub const fn h_size(x: u32) -> u32 {
    x & 0x1FFF
}
pub const fn v_size(x: u32) -> u32 {
    (x & 0x1FFF) << 16
}
pub const fn h_prescaled_size(x: u32) -> u32 {
    x & 0x7FFF
}
pub const fn v_prescaled_size(x: u32) -> u32 {
    (x & 0x1FFF) << 16
}
pub const fn h_dda_inc(x: u32) -> u32 {
    x & 0xFFFF
}
pub const fn v_dda_inc(x: u32) -> u32 {
    (x & 0xFFFF) << 16
}
pub const fn line_stride(x: u32) -> u32 {
    x
}
pub const fn uv_line_stride(x: u32) -> u32 {
    (x & 0xFFFF) << 16
}
pub const PITCH: u32 = 0;
pub const TILED: u32 = 1;
pub const BLOCK: u32 = 2;
pub const fn block_height(x: u32) -> u32 {
    (x & 0x7) << 4
}
