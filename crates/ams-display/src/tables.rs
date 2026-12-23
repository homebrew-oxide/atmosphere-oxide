// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Register values for the display, in the order in which they are written.

use ams_reg::Register;
use ams_tegra::clkrst::{self, ClkRst};
use ams_tegra::mipi_cal::{self, MipiCal};

use crate::registers::dc::{self, Dc, *};
use crate::registers::dsi::{self, Dsi, *};

pub type Table<B> = &'static [(Register<B>, u32)];

pub const PLLD01_ERISTA: Table<ClkRst> = &[
    (clkrst::CLK_SOURCE_DISP1, 0x40000000),
    (clkrst::PLLD_BASE, 0x4830A001),
    (clkrst::PLLD_MISC1, 0x00000020),
    (clkrst::PLLD_MISC, 0x002D0AAA),
];

pub const PLLD01_MARIKO: Table<ClkRst> = &[
    (clkrst::CLK_SOURCE_DISP1, 0x40000000),
    (clkrst::PLLD_BASE, 0x4830A001),
    (clkrst::PLLD_MISC1, 0x00000000),
    (clkrst::PLLD_MISC, 0x002DFC00),
];

pub const DC01: Table<Dc> = &[
    (dc::CMD_STATE_ACCESS, 0),
    (dc::CMD_STATE_CONTROL, GENERAL_UPDATE),
    (dc::CMD_STATE_CONTROL, GENERAL_ACT_REQ),
    (dc::CMD_REG_ACT_CONTROL, 0x54),
    (dc::CMD_STATE_CONTROL, GENERAL_UPDATE),
    (dc::CMD_STATE_CONTROL, GENERAL_ACT_REQ),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::DISP_DC_MCCIF_FIFOCTRL, 0),
    (dc::DISP_DISP_MEM_HIGH_PRIORITY, 0),
    (dc::DISP_DISP_MEM_HIGH_PRIORITY_TIMER, 0),
    (
        dc::CMD_DISPLAY_POWER_CONTROL,
        PW0_ENABLE | PW1_ENABLE | PW2_ENABLE | PW3_ENABLE | PW4_ENABLE | PM0_ENABLE | PM1_ENABLE,
    ),
    (dc::CMD_GENERAL_INCR_SYNCPT_CNTRL, SYNCPT_CNTRL_NO_STALL),
    (dc::CMD_CONT_SYNCPT_VSYNC, SYNCPT_VSYNC_ENABLE | 0x9),
    (
        dc::CMD_STATE_CONTROL,
        GENERAL_UPDATE | WIN_A_UPDATE | WIN_B_UPDATE | WIN_C_UPDATE,
    ),
    (
        dc::CMD_STATE_CONTROL,
        GENERAL_ACT_REQ | WIN_A_ACT_REQ | WIN_B_ACT_REQ | WIN_C_ACT_REQ,
    ),
    (dc::CMD_STATE_ACCESS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_DV_CONTROL, 0),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_CSC_YOF, 0xF0),
    (dc::WIN_CSC_KYRGB, 0x12A),
    (dc::WIN_CSC_KUR, 0),
    (dc::WIN_CSC_KVR, 0x198),
    (dc::WIN_CSC_KUG, 0x39B),
    (dc::WIN_CSC_KVG, 0x32F),
    (dc::WIN_CSC_KUB, 0x204),
    (dc::WIN_CSC_KVB, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_DV_CONTROL, 0),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_CSC_YOF, 0xF0),
    (dc::WIN_CSC_KYRGB, 0x12A),
    (dc::WIN_CSC_KUR, 0),
    (dc::WIN_CSC_KVR, 0x198),
    (dc::WIN_CSC_KUG, 0x39B),
    (dc::WIN_CSC_KVG, 0x32F),
    (dc::WIN_CSC_KUB, 0x204),
    (dc::WIN_CSC_KVB, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_DV_CONTROL, 0),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_CSC_YOF, 0xF0),
    (dc::WIN_CSC_KYRGB, 0x12A),
    (dc::WIN_CSC_KUR, 0),
    (dc::WIN_CSC_KVR, 0x198),
    (dc::WIN_CSC_KUG, 0x39B),
    (dc::WIN_CSC_KVG, 0x32F),
    (dc::WIN_CSC_KUB, 0x204),
    (dc::WIN_CSC_KVB, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::DISP_DISP_COLOR_CONTROL, BASE_COLOR_SIZE_888),
    (dc::DISP_DISP_INTERFACE_CONTROL, DISP_DATA_FORMAT_DF1P1C),
    (dc::COM_PIN_OUTPUT_POLARITY.add(4), 0x1000000),
    (dc::COM_PIN_OUTPUT_POLARITY.add(12), 0),
    (dc::DISP_BLEND_BACKGROUND_COLOR, 0),
    (dc::COM_CRC_CONTROL, 0),
    (
        dc::CMD_STATE_CONTROL,
        GENERAL_UPDATE | WIN_A_UPDATE | WIN_B_UPDATE | WIN_C_UPDATE,
    ),
    (
        dc::CMD_STATE_CONTROL,
        GENERAL_ACT_REQ | WIN_A_ACT_REQ | WIN_B_ACT_REQ | WIN_C_ACT_REQ,
    ),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_BLEND_LAYER_CONTROL, 0x10000FF),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_BLEND_LAYER_CONTROL, 0x10000FF),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_BLEND_LAYER_CONTROL, 0x10000FF),
    (dc::CMD_DISPLAY_COMMAND_OPTION0, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::DISP_DISP_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_COMMAND, 0),
    (
        dc::CMD_STATE_CONTROL,
        GENERAL_UPDATE | WIN_A_UPDATE | WIN_B_UPDATE | WIN_C_UPDATE,
    ),
    (
        dc::CMD_STATE_CONTROL,
        GENERAL_ACT_REQ | WIN_A_ACT_REQ | WIN_B_ACT_REQ | WIN_C_ACT_REQ,
    ),
];

pub const DSI_INIT01: Table<Dsi> = &[
    (dsi::WR_DATA, 0x0),
    (dsi::INT_ENABLE, 0x0),
    (dsi::INT_STATUS, 0x0),
    (dsi::INT_MASK, 0x0),
    (dsi::INIT_SEQ_DATA_0, 0x0),
    (dsi::INIT_SEQ_DATA_1, 0x0),
    (dsi::INIT_SEQ_DATA_2, 0x0),
    (dsi::INIT_SEQ_DATA_3, 0x0),
];

pub const DSI_INIT02_ERISTA: Table<Dsi> = &[(dsi::INIT_SEQ_DATA_15, 0x0)];

pub const DSI_INIT02_MARIKO: Table<Dsi> = &[(dsi::INIT_SEQ_DATA_15_MARIKO, 0x0)];

pub const DSI_INIT03: Table<Dsi> = &[
    (dsi::DCS_CMDS, 0),
    (dsi::PKT_SEQ_0_LO, 0),
    (dsi::PKT_SEQ_1_LO, 0),
    (dsi::PKT_SEQ_2_LO, 0),
    (dsi::PKT_SEQ_3_LO, 0),
    (dsi::PKT_SEQ_4_LO, 0),
    (dsi::PKT_SEQ_5_LO, 0),
    (dsi::PKT_SEQ_0_HI, 0),
    (dsi::PKT_SEQ_1_HI, 0),
    (dsi::PKT_SEQ_2_HI, 0),
    (dsi::PKT_SEQ_3_HI, 0),
    (dsi::PKT_SEQ_4_HI, 0),
    (dsi::PKT_SEQ_5_HI, 0),
];

pub const DSI_INIT04_ERISTA: Table<Dsi> = &[];

pub const DSI_INIT04_MARIKO: Table<Dsi> = &[
    (dsi::PAD_CONTROL_1, 0),
    (dsi::PAD_CONTROL_2, 0),
    (dsi::PAD_CONTROL_3, 0),
    (dsi::PAD_CONTROL_4, 0),
    (dsi::PAD_CONTROL_5_MARIKO, 0),
    (dsi::PAD_CONTROL_6_MARIKO, 0),
    (dsi::PAD_CONTROL_7_MARIKO, 0),
];

pub const DSI_INIT05: Table<Dsi> = &[
    (dsi::PAD_CONTROL_CD, 0),
    (dsi::SOL_DELAY, 0x18),
    (dsi::MAX_THRESHOLD, 0x1E0),
    (dsi::TRIGGER, 0),
    (dsi::INIT_SEQ_CONTROL, 0),
    (dsi::PKT_LEN_0_1, 0),
    (dsi::PKT_LEN_2_3, 0),
    (dsi::PKT_LEN_4_5, 0),
    (dsi::PKT_LEN_6_7, 0),
    (dsi::PAD_CONTROL_1, 0),
];

pub const DSI_INIT06: Table<Dsi> = &[
    (dsi::PHY_TIMING_1, 0x40A0E05),
    (dsi::PHY_TIMING_2, 0x30109),
    (dsi::BTA_TIMING, 0x190A14),
    (dsi::TIMEOUT_0, timeout_lrx(0x2000) | timeout_htx(0xFFFF)),
    (dsi::TIMEOUT_1, timeout_pr(0x765) | timeout_ta(0x2000)),
    (dsi::TO_TALLY, 0),
    (
        dsi::PAD_CONTROL_0,
        pad_control_vs1_pulldn(0) | pad_control_vs1_pdio(0),
    ),
    (dsi::POWER_CONTROL, POWER_CONTROL_ENABLE),
    (dsi::POWER_CONTROL, POWER_CONTROL_ENABLE),
    (dsi::POWER_CONTROL, 0),
    (dsi::POWER_CONTROL, 0),
    (dsi::PAD_CONTROL_1, 0),
];

pub const DSI_INIT07: Table<Dsi> = &[
    (dsi::PHY_TIMING_1, 0x40A0E05),
    (dsi::PHY_TIMING_2, 0x30118),
    (dsi::BTA_TIMING, 0x190A14),
    (dsi::TIMEOUT_0, timeout_lrx(0x2000) | timeout_htx(0xFFFF)),
    (dsi::TIMEOUT_1, timeout_pr(0x1343) | timeout_ta(0x2000)),
    (dsi::TO_TALLY, 0),
    (
        dsi::HOST_CONTROL,
        HOST_CONTROL_CRC_RESET | HOST_CONTROL_TX_TRIG_HOST | HOST_CONTROL_CS | HOST_CONTROL_ECC,
    ),
    (dsi::CONTROL, control_lanes(3) | CONTROL_HOST_ENABLE),
    (dsi::POWER_CONTROL, POWER_CONTROL_ENABLE),
    (dsi::POWER_CONTROL, POWER_CONTROL_ENABLE),
    (dsi::MAX_THRESHOLD, 0x40),
    (dsi::TRIGGER, 0),
    (dsi::TX_CRC, 0),
    (dsi::INIT_SEQ_CONTROL, 0),
];

pub const DSI_PHY_TIMING_ERISTA: Table<Dsi> = &[(dsi::PHY_TIMING_0, 0x6070601)];

pub const DSI_PHY_TIMING_MARIKO: Table<Dsi> = &[(dsi::PHY_TIMING_0, 0x6070603)];

/// Packets for the controller of a panel from Japan Display.
pub const JDI_INIT: &[&[u32]] = &[
    &[0x439, 0x9483FFB9],
    &[0xBD15],
    &[
        0x1939, 0xAAAAAAD8, 0xAAAAAAEB, 0xAAEBAAAA, 0xAAAAAAAA, 0xAAAAAAEB, 0xAAEBAAAA, 0xAA,
    ],
    &[0x1BD15],
    &[
        0x2739, 0xFFFFFFD8, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF,
        0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFF,
    ],
    &[0x2BD15],
    &[0xF39, 0xFFFFFFD8, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFF],
    &[0xBD15],
    &[0x6D915],
    &[0x439, 0xB9],
    &[0x1105],
];

/// Follows [`JDI_INIT`] after a pause of 180 milliseconds.
pub const JDI_INIT_END: &[&[u32]] = &[&[0x2905]];

pub const PLLD02_ERISTA: Table<ClkRst> = &[
    (clkrst::PLLD_BASE, 0x4810C001),
    (clkrst::PLLD_MISC1, 0x00000020),
    (clkrst::PLLD_MISC, 0x002D0AAA),
];

pub const PLLD02_MARIKO: Table<ClkRst> = &[
    (clkrst::PLLD_BASE, 0x4810C001),
    (clkrst::PLLD_MISC1, 0x00000000),
    (clkrst::PLLD_MISC, 0x002DFC00),
];

pub const DSI_INIT08: Table<Dsi> = &[(dsi::PAD_CONTROL_1, 0)];

pub const DSI_INIT09: Table<Dsi> = &[
    (dsi::PHY_TIMING_1, 0x40A0E05),
    (dsi::PHY_TIMING_2, 0x30172),
    (dsi::BTA_TIMING, 0x190A14),
    (dsi::TIMEOUT_0, timeout_lrx(0x2000) | timeout_htx(0xA40)),
    (dsi::TIMEOUT_1, timeout_pr(0x5A2F) | timeout_ta(0x2000)),
    (dsi::TO_TALLY, 0),
    (dsi::PKT_SEQ_0_LO, 0x40000208),
    (dsi::PKT_SEQ_2_LO, 0x40000308),
    (dsi::PKT_SEQ_4_LO, 0x40000308),
    (dsi::PKT_SEQ_1_LO, 0x40000308),
    (dsi::PKT_SEQ_3_LO, 0x3F3B2B08),
    (dsi::PKT_SEQ_3_HI, 0x2CC),
    (dsi::PKT_SEQ_5_LO, 0x3F3B2B08),
    (dsi::PKT_SEQ_5_HI, 0x2CC),
    (dsi::PKT_LEN_0_1, 0xCE0000),
    (dsi::PKT_LEN_2_3, 0x87001A2),
    (dsi::PKT_LEN_4_5, 0x190),
    (dsi::PKT_LEN_6_7, 0x190),
    (dsi::HOST_CONTROL, 0),
];

pub const DSI_INIT10: Table<Dsi> = &[
    (dsi::TRIGGER, 0),
    (dsi::CONTROL, 0),
    (dsi::SOL_DELAY, 6),
    (dsi::MAX_THRESHOLD, 0x1E0),
    (dsi::POWER_CONTROL, POWER_CONTROL_ENABLE),
    (
        dsi::CONTROL,
        CONTROL_HS_CLK_CTRL | control_format(3) | control_lanes(3) | CONTROL_VIDEO_ENABLE,
    ),
    (
        dsi::HOST_CONTROL,
        HOST_CONTROL_HS | HOST_CONTROL_FIFO_SEL | HOST_CONTROL_CS | HOST_CONTROL_ECC,
    ),
    (
        dsi::CONTROL,
        CONTROL_HS_CLK_CTRL | control_format(3) | control_lanes(3) | CONTROL_VIDEO_ENABLE,
    ),
    (dsi::HOST_CONTROL, HOST_CONTROL_CS | HOST_CONTROL_ECC),
    (
        dsi::HOST_CONTROL,
        HOST_CONTROL_HS | HOST_CONTROL_CS | HOST_CONTROL_ECC,
    ),
];

pub const DSI_INIT11_ERISTA: Table<Dsi> = &[
    (dsi::PAD_CONTROL_1, 0),
    (dsi::PAD_CONTROL_2, 0),
    (
        dsi::PAD_CONTROL_3,
        pad_preemp_pd_clk(0x3) | pad_preemp_pu_clk(0x3) | pad_preemp_pd(0x03) | pad_preemp_pu(0x3),
    ),
    (dsi::PAD_CONTROL_4, 0),
];

pub const DSI_INIT11_MARIKO: Table<Dsi> = &[
    (dsi::PAD_CONTROL_1, 0),
    (dsi::PAD_CONTROL_2, 0),
    (dsi::PAD_CONTROL_3, 0),
    (dsi::PAD_CONTROL_4, 0x77777),
    (dsi::PAD_CONTROL_5_MARIKO, 0x77777),
    (
        dsi::PAD_CONTROL_6_MARIKO,
        pad_preemp_pd_clk(0x1) | pad_preemp_pu_clk(0x1) | pad_preemp_pd(0x01) | pad_preemp_pu(0x1),
    ),
    (dsi::PAD_CONTROL_7_MARIKO, 0),
];

pub const MIPI_CAL01: Table<MipiCal> = &[
    (mipi_cal::MIPI_BIAS_PAD_CFG2, 0),
    (mipi_cal::CIL_MIPI_CAL_STATUS, 0xF3F10000),
    (mipi_cal::MIPI_BIAS_PAD_CFG0, 1),
    (mipi_cal::MIPI_BIAS_PAD_CFG2, 0),
];

pub const MIPI_CAL02_ERISTA: Table<MipiCal> = &[
    (mipi_cal::MIPI_BIAS_PAD_CFG2, 0x10010),
    (mipi_cal::MIPI_BIAS_PAD_CFG1, 0x300),
];

pub const MIPI_CAL02_MARIKO: Table<MipiCal> = &[
    (mipi_cal::MIPI_BIAS_PAD_CFG2, 0x10010),
    (mipi_cal::MIPI_BIAS_PAD_CFG1, 0),
];

pub const MIPI_CAL03_ERISTA: Table<MipiCal> = &[
    (mipi_cal::DSIA_MIPI_CAL_CONFIG, 0x200200),
    (mipi_cal::DSIB_MIPI_CAL_CONFIG, 0x200200),
    (mipi_cal::DSIA_MIPI_CAL_CONFIG_2, 0x200002),
    (mipi_cal::DSIB_MIPI_CAL_CONFIG_2, 0x200002),
    (mipi_cal::CILA_MIPI_CAL_CONFIG, 0),
    (mipi_cal::CILB_MIPI_CAL_CONFIG, 0),
];

pub const MIPI_CAL03_MARIKO: Table<MipiCal> = &[
    (mipi_cal::DSIA_MIPI_CAL_CONFIG, 0x200006),
    (mipi_cal::DSIB_MIPI_CAL_CONFIG, 0x200006),
    (mipi_cal::DSIA_MIPI_CAL_CONFIG_2, 0x260000),
    (mipi_cal::DSIB_MIPI_CAL_CONFIG_2, 0x260000),
    (mipi_cal::CILA_MIPI_CAL_CONFIG, 0),
    (mipi_cal::CILB_MIPI_CAL_CONFIG, 0),
];

pub const MIPI_CAL04: Table<MipiCal> = &[
    (mipi_cal::CILC_MIPI_CAL_CONFIG, 0),
    (mipi_cal::CILD_MIPI_CAL_CONFIG, 0),
    (mipi_cal::CILE_MIPI_CAL_CONFIG, 0),
    (mipi_cal::CILF_MIPI_CAL_CONFIG, 0),
    (mipi_cal::DSIC_MIPI_CAL_CONFIG, 0),
    (mipi_cal::DSID_MIPI_CAL_CONFIG, 0),
    (mipi_cal::DSIB_MIPI_CAL_CONFIG_2, 0),
    (mipi_cal::DSIC_MIPI_CAL_CONFIG_2, 0),
    (mipi_cal::DSID_MIPI_CAL_CONFIG_2, 0),
    (mipi_cal::MIPI_CAL_CTRL, 0x2A000001),
];

pub const DC02: Table<Dc> = &[
    (dc::CMD_STATE_ACCESS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_DV_CONTROL, 0),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_CSC_YOF, 0xF0),
    (dc::WIN_CSC_KYRGB, 0x12A),
    (dc::WIN_CSC_KUR, 0),
    (dc::WIN_CSC_KVR, 0x198),
    (dc::WIN_CSC_KUG, 0x39B),
    (dc::WIN_CSC_KVG, 0x32F),
    (dc::WIN_CSC_KUB, 0x204),
    (dc::WIN_CSC_KVB, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_DV_CONTROL, 0),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_CSC_YOF, 0xF0),
    (dc::WIN_CSC_KYRGB, 0x12A),
    (dc::WIN_CSC_KUR, 0),
    (dc::WIN_CSC_KVR, 0x198),
    (dc::WIN_CSC_KUG, 0x39B),
    (dc::WIN_CSC_KVG, 0x32F),
    (dc::WIN_CSC_KUB, 0x204),
    (dc::WIN_CSC_KVB, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_DV_CONTROL, 0),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_CSC_YOF, 0xF0),
    (dc::WIN_CSC_KYRGB, 0x12A),
    (dc::WIN_CSC_KUR, 0),
    (dc::WIN_CSC_KVR, 0x198),
    (dc::WIN_CSC_KUG, 0x39B),
    (dc::WIN_CSC_KVG, 0x32F),
    (dc::WIN_CSC_KUB, 0x204),
    (dc::WIN_CSC_KVB, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::DISP_DISP_COLOR_CONTROL, BASE_COLOR_SIZE_888),
    (dc::DISP_DISP_INTERFACE_CONTROL, DISP_DATA_FORMAT_DF1P1C),
    (dc::COM_PIN_OUTPUT_POLARITY.add(4), 0x1000000),
    (dc::COM_PIN_OUTPUT_POLARITY.add(12), 0),
    (dc::DISP_BLEND_BACKGROUND_COLOR, 0),
    (dc::COM_CRC_CONTROL, 0),
    (
        dc::CMD_STATE_CONTROL,
        GENERAL_UPDATE | WIN_A_UPDATE | WIN_B_UPDATE | WIN_C_UPDATE,
    ),
    (
        dc::CMD_STATE_CONTROL,
        GENERAL_ACT_REQ | WIN_A_ACT_REQ | WIN_B_ACT_REQ | WIN_C_ACT_REQ,
    ),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_BLEND_LAYER_CONTROL, 0x10000FF),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_BLEND_LAYER_CONTROL, 0x10000FF),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_BLEND_LAYER_CONTROL, 0x10000FF),
    (dc::CMD_DISPLAY_COMMAND_OPTION0, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::DISP_DISP_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_COMMAND, 0),
    (
        dc::CMD_STATE_CONTROL,
        GENERAL_UPDATE | WIN_A_UPDATE | WIN_B_UPDATE | WIN_C_UPDATE,
    ),
    (
        dc::CMD_STATE_CONTROL,
        GENERAL_ACT_REQ | WIN_A_ACT_REQ | WIN_B_ACT_REQ | WIN_C_ACT_REQ,
    ),
    (dc::CMD_STATE_ACCESS, 0),
    (dc::DISP_DISP_TIMING_OPTIONS, 0),
    (dc::DISP_REF_TO_SYNC, 1 << 16),
    (dc::DISP_SYNC_WIDTH, 0x10048),
    (dc::DISP_BACK_PORCH, 0x90048),
    (dc::DISP_ACTIVE, 0x50002D0),
    (dc::DISP_FRONT_PORCH, 0xA0088),
    (
        dc::DISP_SHIFT_CLOCK_OPTIONS,
        SC1_H_QUALIFIER_NONE | SC0_H_QUALIFIER_NONE,
    ),
    (dc::COM_PIN_OUTPUT_ENABLE.add(4), 0),
    (
        dc::DISP_DATA_ENABLE_OPTIONS,
        DE_SELECT_ACTIVE | DE_CONTROL_NORMAL,
    ),
    (dc::DISP_DISP_INTERFACE_CONTROL, DISP_DATA_FORMAT_DF1P1C),
    (dc::DISP_DISP_CLOCK_CONTROL, 0),
    (dc::CMD_DISPLAY_COMMAND_OPTION0, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::DISP_DISP_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_COMMAND, DISP_CTRL_MODE_C_DISPLAY),
    (dc::CMD_STATE_CONTROL, GENERAL_UPDATE),
    (dc::CMD_STATE_CONTROL, GENERAL_ACT_REQ),
    (dc::CMD_STATE_ACCESS, READ_MUX | WRITE_MUX),
    (dc::DISP_FRONT_PORCH, 0xA0088),
    (dc::CMD_STATE_ACCESS, 0),
    (dc::CMD_STATE_CONTROL, GENERAL_UPDATE),
    (dc::CMD_STATE_CONTROL, GENERAL_ACT_REQ),
    (dc::CMD_GENERAL_INCR_SYNCPT, 0x301),
    (dc::CMD_GENERAL_INCR_SYNCPT, 0x301),
    (dc::CMD_STATE_CONTROL, GENERAL_UPDATE),
    (dc::CMD_STATE_CONTROL, GENERAL_ACT_REQ),
    (dc::CMD_STATE_ACCESS, 0),
    (
        dc::DISP_DISP_CLOCK_CONTROL,
        PIXEL_CLK_DIVIDER_PCD1 | shift_clk_divider(4),
    ),
    (dc::DISP_DISP_COLOR_CONTROL, BASE_COLOR_SIZE_888),
    (dc::CMD_DISPLAY_COMMAND_OPTION0, 0),
];

/// Shows the frame buffer. The driver puts in its address.
pub const FRAME_BUFFER: Table<Dc> = &[
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_C_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_B_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::CMD_DISPLAY_WINDOW_HEADER, WINDOW_A_SELECT),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::DISP_DISP_WIN_OPTIONS, DSI_ENABLE),
    (dc::WIN_COLOR_DEPTH, WIN_COLOR_DEPTH_B8G8R8A8),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::WIN_POSITION, 0),
    (dc::WIN_H_INITIAL_DDA, 0),
    (dc::WIN_V_INITIAL_DDA, 0),
    (
        dc::WIN_PRESCALED_SIZE,
        v_prescaled_size(1280) | h_prescaled_size(2880),
    ),
    (dc::WIN_DDA_INC, v_dda_inc(0x1000) | h_dda_inc(0x1000)),
    (dc::WIN_SIZE, v_size(1280) | h_size(720)),
    (dc::WIN_LINE_STRIDE, 0x6000C00),
    (dc::WIN_BUFFER_CONTROL, 0),
    (dc::WINBUF_SURFACE_KIND, 0),
    (dc::WINBUF_START_ADDR, 0),
    (dc::WINBUF_ADDR_H_OFFSET, 0),
    (dc::WINBUF_ADDR_V_OFFSET, 0),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::DISP_DISP_WIN_OPTIONS, DSI_ENABLE),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::DISP_DISP_WIN_OPTIONS, DSI_ENABLE),
    (dc::WIN_WIN_OPTIONS, 0),
    (dc::DISP_DISP_WIN_OPTIONS, DSI_ENABLE),
    (dc::WIN_WIN_OPTIONS, WIN_ENABLE),
    (dc::CMD_DISPLAY_COMMAND, DISP_CTRL_MODE_C_DISPLAY),
    (dc::CMD_STATE_CONTROL, GENERAL_UPDATE | WIN_A_UPDATE),
    (dc::CMD_STATE_CONTROL, GENERAL_ACT_REQ | WIN_A_ACT_REQ),
];

/// The `boot` module turns the display off with this table and the next ones.
pub const DC_FINI01: Table<Dc> = &[
    (dc::DISP_FRONT_PORCH, 0xA0088),
    (dc::CMD_INT_MASK, 0),
    (dc::CMD_STATE_ACCESS, 0),
    (dc::CMD_INT_ENABLE, 0),
    (dc::CMD_CONT_SYNCPT_VSYNC, 0),
    (dc::CMD_DISPLAY_COMMAND, DISP_CTRL_MODE_STOP),
    (dc::CMD_STATE_CONTROL, GENERAL_UPDATE),
    (dc::CMD_STATE_CONTROL, GENERAL_ACT_REQ),
    (dc::CMD_STATE_CONTROL, GENERAL_UPDATE),
    (dc::CMD_GENERAL_INCR_SYNCPT, 0x301),
    (dc::CMD_GENERAL_INCR_SYNCPT, 0x301),
    (dc::CMD_STATE_CONTROL, GENERAL_UPDATE),
    (dc::CMD_STATE_CONTROL, GENERAL_ACT_REQ),
];

pub const DSI_FINI01: Table<Dsi> = &[(dsi::POWER_CONTROL, 0), (dsi::PAD_CONTROL_1, 0)];

pub const DSI_FINI02: Table<Dsi> = &[
    (dsi::PHY_TIMING_1, 0x40A0E05),
    (dsi::PHY_TIMING_2, 0x30118),
    (dsi::BTA_TIMING, 0x190A14),
    (dsi::TIMEOUT_0, timeout_lrx(0x2000) | timeout_htx(0xFFFF)),
    (dsi::TIMEOUT_1, timeout_pr(0x1343) | timeout_ta(0x2000)),
    (dsi::TO_TALLY, 0),
    (
        dsi::HOST_CONTROL,
        HOST_CONTROL_CRC_RESET | HOST_CONTROL_TX_TRIG_HOST | HOST_CONTROL_CS | HOST_CONTROL_ECC,
    ),
    (dsi::CONTROL, control_lanes(3) | CONTROL_HOST_ENABLE),
    (dsi::POWER_CONTROL, POWER_CONTROL_ENABLE),
    (dsi::MAX_THRESHOLD, 0x40),
    (dsi::TRIGGER, 0),
    (dsi::TX_CRC, 0),
    (dsi::INIT_SEQ_CONTROL, 0),
];

pub const JDI_FINI: &[&[u32]] = &[
    &[0x439, 0x9483FFB9],
    &[
        0x2139, 0x191919D5, 0x19191919, 0x19191919, 0x19191919, 0x19191919, 0x19191919, 0x19191919,
        0x19191919, 0x19,
    ],
    &[0xB39, 0x4F0F41B1, 0xF179A433, 0x2D81],
    &[0x439, 0xB9],
];

pub const AUO_FINI: &[&[u32]] = &[
    &[0x439, 0x9483FFB9],
    &[
        0x2C39, 0x191919D5, 0x19191919, 0x19191919, 0x19191919, 0x19191919, 0x19191919, 0x19191919,
        0x19191919, 0x19191919, 0x19191919, 0x19191919,
    ],
    &[
        0x2C39, 0x191919D6, 0x19191919, 0x19191919, 0x19191919, 0x19191919, 0x19191919, 0x19191919,
        0x19191919, 0x19191919, 0x19191919, 0x19191919,
    ],
    &[0xB39, 0x711148B1, 0x71143209, 0x114D31],
    &[0x439, 0xB9],
];
