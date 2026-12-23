// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The clock and reset controller.
//!
//! Upstream's names have a `CLK_RST_CONTROLLER_` prefix.

use ams_reg::{Field, FieldSet, Register, fields, registers, values};

use crate::{Power, Switch};

registers! {
    /// The clock and reset controller.
    pub block ClkRst: 0x1000;

    RST_SOURCE = 0x000;

    CCLK_BURST_POLICY = 0x020;
    SUPER_CCLK_DIVIDER = 0x024;
    SCLK_BURST_POLICY = 0x028;
    SUPER_SCLK_DIVIDER = 0x02C;
    CLK_SYSTEM_RATE = 0x030;
    MISC_CLK_ENB = 0x048;
    OSC_CTRL = 0x050;
    PLLC_BASE = 0x080;
    PLLC_OUT = 0x084;
    PLLC_MISC = 0x088;
    PLLC_MISC1 = 0x08C;
    PLLM_BASE = 0x090;
    PLLM_MISC1 = 0x098;
    PLLM_MISC2 = 0x09C;
    PLLD_BASE = 0x0D0;
    PLLD_MISC1 = 0x0D8;
    PLLD_MISC = 0x0DC;
    PLLX_BASE = 0x0E0;
    PLLX_MISC = 0x0E4;
    CCLKG_BURST_POLICY = 0x368;
    SUPER_CCLKG_DIVIDER = 0x36C;
    CCLKLP_BURST_POLICY = 0x370;
    SUPER_CCLKLP_DIVIDER = 0x374;
    CPU_SOFTRST_CTRL2 = 0x388;
    PLLX_MISC1 = 0x510;
    PLLX_MISC2 = 0x514;
    PLLX_MISC3 = 0x518;
    SPARE_REG0 = 0x55C;
    PLLC4_BASE = 0x5A4;
    PLLC_MISC2 = 0x5D0;
    PLLMB_BASE = 0x5E8;
    PLLMB_MISC1 = 0x5EC;

    PLLM_SS_CFG = 0x774;
    PLLM_SS_CTRL1 = 0x778;
    PLLM_SS_CTRL2 = 0x77C;
    PLLMB_SS_CFG = 0x780;
    PLLMB_SS_CTRL1 = 0x784;
    PLLMB_SS_CTRL2 = 0x788;

    LVL2_CLK_GATE_OVRA = 0x0F8;
    LVL2_CLK_GATE_OVRB = 0x0FC;
    LVL2_CLK_GATE_OVRC = 0x3A0;
    LVL2_CLK_GATE_OVRD = 0x3A4;
    LVL2_CLK_GATE_OVRE = 0x554;

    RST_DEVICES_L = 0x004;
    RST_DEVICES_H = 0x008;
    RST_DEVICES_U = 0x00C;
    RST_DEVICES_X = 0x28C;
    RST_DEVICES_Y = 0x2A4;
    RST_DEVICES_V = 0x358;
    RST_DEVICES_W = 0x35C;

    CLK_OUT_ENB_L = 0x010;
    CLK_OUT_ENB_H = 0x014;
    CLK_OUT_ENB_U = 0x018;
    CLK_OUT_ENB_X = 0x280;
    CLK_OUT_ENB_Y = 0x298;
    CLK_OUT_ENB_V = 0x360;
    CLK_OUT_ENB_W = 0x364;

    CLK_SOURCE_PWM = 0x110;
    CLK_SOURCE_I2C1 = 0x124;
    CLK_SOURCE_I2C5 = 0x128;
    CLK_SOURCE_DISP1 = 0x138;
    CLK_SOURCE_VI = 0x148;
    CLK_SOURCE_SDMMC1 = 0x150;
    CLK_SOURCE_SDMMC2 = 0x154;
    CLK_SOURCE_SDMMC4 = 0x164;
    CLK_SOURCE_UARTA = 0x178;
    CLK_SOURCE_UARTB = 0x17C;
    CLK_SOURCE_HOST1X = 0x180;
    CLK_SOURCE_I2C2 = 0x198;
    CLK_SOURCE_EMC = 0x19C;
    CLK_SOURCE_UARTC = 0x1A0;
    CLK_SOURCE_I2C3 = 0x1B8;
    CLK_SOURCE_SDMMC3 = 0x1BC;
    CLK_SOURCE_CSITE = 0x1D4;
    CLK_SOURCE_TSEC = 0x1F4;
    CLK_SOURCE_MSELECT = 0x3B4;
    CLK_SOURCE_I2C4 = 0x3C4;
    CLK_SOURCE_ACTMON = 0x3E8;
    CLK_SOURCE_SOR1 = 0x410;
    CLK_SOURCE_SE = 0x42C;
    CLK_SOURCE_DSIA_LP = 0x620;
    CLK_SOURCE_DVFS_REF = 0x62C;
    CLK_SOURCE_DVFS_SOC = 0x630;
    CLK_SOURCE_I2C6 = 0x65C;
    CLK_SOURCE_EMC_DLL = 0x664;
    CLK_SOURCE_UART_FST_MIPI_CAL = 0x66C;
    CLK_SOURCE_SDMMC_LEGACY_TM = 0x694;
    CLK_SOURCE_NVENC = 0x6A0;
    CLK_SOURCE_EMC_SAFE = 0x724;

    RST_DEV_L_SET = 0x300;
    RST_DEV_H_SET = 0x308;
    RST_DEV_U_SET = 0x310;
    RST_DEV_V_SET = 0x430;
    RST_DEV_W_SET = 0x438;
    RST_DEV_X_SET = 0x290;
    RST_DEV_Y_SET = 0x2A8;

    RST_DEV_L_CLR = 0x304;
    RST_DEV_H_CLR = 0x30C;
    RST_DEV_U_CLR = 0x314;
    RST_DEV_V_CLR = 0x434;
    RST_DEV_W_CLR = 0x43C;
    RST_DEV_X_CLR = 0x294;
    RST_DEV_Y_CLR = 0x2AC;

    CLK_ENB_L_SET = 0x320;
    CLK_ENB_H_SET = 0x328;
    CLK_ENB_U_SET = 0x330;
    CLK_ENB_V_SET = 0x440;
    CLK_ENB_W_SET = 0x448;
    CLK_ENB_X_SET = 0x284;
    CLK_ENB_Y_SET = 0x29C;

    CLK_ENB_L_CLR = 0x324;
    CLK_ENB_H_CLR = 0x32C;
    CLK_ENB_U_CLR = 0x334;
    CLK_ENB_X_CLR = 0x288;
    CLK_ENB_Y_CLR = 0x2A0;
    CLK_ENB_V_CLR = 0x444;
    CLK_ENB_W_CLR = 0x44C;

    RST_CPUG_CMPLX_SET = 0x450;
    RST_CPUG_CMPLX_CLR = 0x454;
}

pub const RST_I2C1_INDEX: u32 = 12;
pub const RST_I2C2_INDEX: u32 = 22;
pub const RST_I2C3_INDEX: u32 = 3;
pub const RST_I2C4_INDEX: u32 = 7;
pub const RST_I2C5_INDEX: u32 = 15;
pub const RST_I2C6_INDEX: u32 = 6;

pub const RST_PWM_INDEX: u32 = 17;

pub const RST_UARTA_INDEX: u32 = 6;
pub const RST_UARTB_INDEX: u32 = 7;
pub const RST_UARTC_INDEX: u32 = 23;

pub const RST_ACTMON_INDEX: u32 = 23;

pub const CLK_ENB_I2C1_INDEX: u32 = 12;
pub const CLK_ENB_I2C2_INDEX: u32 = 22;
pub const CLK_ENB_I2C3_INDEX: u32 = 3;
pub const CLK_ENB_I2C4_INDEX: u32 = 7;
pub const CLK_ENB_I2C5_INDEX: u32 = 15;
pub const CLK_ENB_I2C6_INDEX: u32 = 6;

pub const CLK_ENB_PWM_INDEX: u32 = 17;

pub const CLK_ENB_UARTA_INDEX: u32 = 6;
pub const CLK_ENB_UARTB_INDEX: u32 = 7;
pub const CLK_ENB_UARTC_INDEX: u32 = 23;

pub const CLK_ENB_ACTMON_INDEX: u32 = 23;

pub const CLK_ENB_DVFS_INDEX: u32 = 27;

pub const CLK_ENB_TZRAM_INDEX: u32 = 30;

pub const CLK_ENB_CACHE2_INDEX: u32 = 31;
pub const CLK_ENB_CRAM2_INDEX: u32 = 24;

pub const CLK_ENB_SE_INDEX: u32 = 31;

pub const CLK_ENB_CSITE_INDEX: u32 = 9;

pub const CLK_ENB_HOST1X_INDEX: u32 = 28;
pub const CLK_ENB_TSEC_INDEX: u32 = 19;
pub const CLK_ENB_SOR0_INDEX: u32 = 22;
pub const CLK_ENB_SOR1_INDEX: u32 = 23;
pub const CLK_ENB_SOR_SAFE_INDEX: u32 = 30;
pub const CLK_ENB_KFUSE_INDEX: u32 = 8;

fields! {
    ClkRst:

    SCLK_BURST_POLICY_SWAKEUP_IDLE_SOURCE: SclkSource = 0;
    SCLK_BURST_POLICY_SWAKEUP_RUN_SOURCE: SclkSource = 4;
    SCLK_BURST_POLICY_SWAKEUP_IRQ_SOURCE: SclkSource = 8;
    SCLK_BURST_POLICY_SWAKEUP_FIQ_SOURCE: SclkSource = 12;
    SCLK_BURST_POLICY_CPU_AUTO_SWAKEUP_FROM_IRQ: SclkBurst = 24;
    SCLK_BURST_POLICY_COP_AUTO_SWAKEUP_FROM_IRQ: SclkBurst = 25;
    SCLK_BURST_POLICY_CPU_AUTO_SWAKEUP_FROM_FIQ: SclkBurst = 26;
    SCLK_BURST_POLICY_COP_AUTO_SWAKEUP_FROM_FIQ: SclkBurst = 27;
    SCLK_BURST_POLICY_SYS_STATE: BurstState = 28;

    SUPER_SCLK_DIVIDER_SUPER_SDIV_DIVISOR = 0, 8;
    SUPER_SCLK_DIVIDER_SUPER_SDIV_DIVIDEND = 8, 8;
    SUPER_SCLK_DIVIDER_SUPER_SDIV_DIS_FROM_CPU_IRQ: SclkDividerIrq = 24;
    SUPER_SCLK_DIVIDER_SUPER_SDIV_DIS_FROM_COP_IRQ: SclkDividerIrq = 25;
    SUPER_SCLK_DIVIDER_SUPER_SDIV_DIS_FROM_CPU_FIQ: SclkDividerIrq = 26;
    SUPER_SCLK_DIVIDER_SUPER_SDIV_DIS_FROM_COP_FIQ: SclkDividerIrq = 27;
    SUPER_SCLK_DIVIDER_SUPER_SDIV_ENB: Switch = 31;

    CLK_SYSTEM_RATE_APB_RATE = 0, 2;
    CLK_SYSTEM_RATE_PCLK_DIS = 3, 1;
    CLK_SYSTEM_RATE_AHB_RATE = 4, 2;
    CLK_SYSTEM_RATE_HCLK_DIS = 7, 1;

    MISC_CLK_ENB_CFG_ALL_VISIBLE = 28, 1;

    OSC_CTRL_XOE: Switch = 0;
    OSC_CTRL_XOFS = 4, 6;
    OSC_CTRL_OSC_FREQ: OscCtrlOscFreq = 28;

    PLLC_BASE_PLLC_DIVM = 0, 8;
    PLLC_BASE_PLLC_DIVN = 10, 8;
    PLLC_BASE_PLLC_LOCK: PllLock = 27;
    PLLC_BASE_PLLC_REF_DIS: PllReference = 29;
    PLLC_BASE_PLLC_ENABLE: Switch = 30;
    PLLC_BASE_PLLC_BYPASS: Switch = 31;

    PLLC_OUT_PLLC_OUT1_RSTN: PllcOutPllcOut1Rstn = 0;
    PLLC_OUT_PLLC_OUT1_CLKEN: Switch = 1;
    PLLC_OUT_PLLC_OUT1_RATIO = 8, 8;
    PLLC_OUT_PLLC_OUT1_DIV_BYP: Switch = 16;

    PLLM_BASE_PLLM_DIVM = 0, 8;
    PLLM_BASE_PLLM_DIVN = 8, 8;
    PLLM_BASE_PLLM_DIVP = 20, 5;
    PLLM_BASE_PLLM_DIVP_B01 = 20, 1;
    PLLM_BASE_PLLM_LOCK: PllLock = 27;
    PLLM_BASE_PLLM_REF_DIS: PllReference = 29;
    PLLM_BASE_PLLM_ENABLE: Switch = 30;
    PLLM_BASE_PLLM_BYPASSPLL: Switch = 31;

    PLLM_MISC2_PLLM_EN_LCKDET: Switch = 4;

    PLLD_BASE_CSI_CLK_SRC: PlldBaseCsiClkSrc = 23;
    PLLD_BASE_PLLD_REF_DIS: PllReference = 29;
    PLLD_BASE_PLLD_ENABLE: Switch = 30;
    PLLD_BASE_PLLD_BYPASS: Switch = 31;

    PLLX_BASE_PLLX_LOCK: PllLock = 27;
    PLLX_BASE_PLLX_REF_DIS: PllReference = 29;
    PLLX_BASE_PLLX_ENABLE: Switch = 30;

    PLLX_MISC_PLLX_LOCK_ENABLE: Switch = 18;

    SUPER_CCLK_DIVIDER_SUPER_CDIV_DIVISOR = 0, 8;
    SUPER_CCLK_DIVIDER_SUPER_CDIV_DIVIDEND = 8, 8;
    SUPER_CCLK_DIVIDER_SUPER_CDIV_DIS_FROM_CPU_IRQ: CclkDividerIrq = 24;
    SUPER_CCLK_DIVIDER_SUPER_CDIV_DIS_FROM_COP_IRQ: CclkDividerIrq = 25;
    SUPER_CCLK_DIVIDER_SUPER_CDIV_DIS_FROM_CPU_FIQ: CclkDividerIrq = 26;
    SUPER_CCLK_DIVIDER_SUPER_CDIV_DIS_FROM_COP_FIQ: CclkDividerIrq = 27;

    SUPER_CCLK_DIVIDER_SUPER_CDIV_ENB: Switch = 31;

    SUPER_CCLKG_DIVIDER_SUPER_CDIV_ENB: Switch = 31;
    SUPER_CCLKLP_DIVIDER_SUPER_CDIV_ENB: Switch = 31;

    CCLK_BURST_POLICY_CWAKEUP_IDLE_SOURCE: CclkSource = 0;
    CCLK_BURST_POLICY_CWAKEUP_RUN_SOURCE: CclkSource = 4;
    CCLK_BURST_POLICY_CWAKEUP_IRQ_SOURCE: CclkSource = 8;
    CCLK_BURST_POLICY_CWAKEUP_FIQ_SOURCE: CclkSource = 12;
    CCLK_BURST_POLICY_CPU_STATE: BurstState = 28;

    CPU_SOFTRST_CTRL2_CAR2PMC_CPU_ACK_WIDTH = 0, 12;

    PLLX_MISC3_PLLX_IDDQ = 3, 1;

    SPARE_REG0_CLK_M_DIVISOR: SpareReg0ClkMDivisor = 2;

    PLLC4_BASE_PLLC4_IDDQ: Power = 18;
    PLLC4_BASE_PLLC4_LOCK: Pllc4BasePllc4Lock = 27;
    PLLC4_BASE_PLLC4_ENABLE: Switch = 30;

    PLLMB_BASE_PLLMB_DIVM = 0, 8;
    PLLMB_BASE_PLLMB_DIVN = 8, 8;
    PLLMB_BASE_PLLMB_DIVP = 20, 5;
    PLLMB_BASE_PLLMB_DIVP_B01 = 20, 1;
    PLLMB_BASE_PLLMB_LOCK: PllLock = 27;
    PLLMB_BASE_PLLMB_ENABLE: Switch = 30;

    LVL2_CLK_GATE_OVRD_ARC_CLK_OVR_ON: Power = 19;
    LVL2_CLK_GATE_OVRD_TSEC_CLK_OVR_ON: Power = 20;
    LVL2_CLK_GATE_OVRD_TSECB_CLK_OVR_ON: Power = 21;
    LVL2_CLK_GATE_OVRD_ISPB_CLK_OVR_ON: Power = 22;
    LVL2_CLK_GATE_OVRD_TZRAM_CLK_OVR_ON: Power = 23;
    LVL2_CLK_GATE_OVRD_QSPI_CLK_OVR_ON: Power = 24;
    LVL2_CLK_GATE_OVRD_A9AVP_CLK_OVR_ON: Power = 26;
    LVL2_CLK_GATE_OVRD_MPCORE_MSELECT_CLK_OVR_ON: Power = 27;
    LVL2_CLK_GATE_OVRD_SDMMC1_LEGACY_TMCLK_OVR_ON: Power = 28;
    LVL2_CLK_GATE_OVRD_SDMMC2_LEGACY_TMCLK_OVR_ON: Power = 29;
    LVL2_CLK_GATE_OVRD_SDMMC3_LEGACY_TMCLK_OVR_ON: Power = 30;
    LVL2_CLK_GATE_OVRD_SDMMC4_LEGACY_TMCLK_OVR_ON: Power = 31;

    CLK_SOURCE_CLK_DIVISOR = 0, 8;
    CLK_SOURCE_CLK_SOURCE = 29, 3;

    CLK_SOURCE_I2C1_I2C1_CLK_SRC: I2cClockSource = 29;
    CLK_SOURCE_I2C1_I2C1_CLK_DIVISOR = 0, 8;
    CLK_SOURCE_I2C5_I2C5_CLK_SRC: I2cClockSource = 29;
    CLK_SOURCE_I2C5_I2C5_CLK_DIVISOR = 0, 8;

    CLK_SOURCE_SDMMC1_SDMMC1_CLK_SRC: ClkSourceSdmmc1ClkSrc = 29;
    CLK_SOURCE_SDMMC2_SDMMC2_CLK_SRC: Sdmmc24ClockSource = 29;
    CLK_SOURCE_SDMMC4_SDMMC4_CLK_SRC: Sdmmc24ClockSource = 29;
    CLK_SOURCE_SDMMC3_SDMMC3_CLK_SRC: ClkSourceSdmmc3ClkSrc = 29;

    CLK_SOURCE_SDMMCX_SDMMCX_CLK_SRC: ClkSourceSdmmcxClkSrc = 29;
    CLK_SOURCE_SDMMC24_SDMMC24_CLK_SRC: Sdmmc24ClockSource = 29;

    CLK_SOURCE_SDMMC1_SDMMC1_CLK_DIVISOR = 0, 8;
    CLK_SOURCE_SDMMC2_SDMMC2_CLK_DIVISOR = 0, 8;
    CLK_SOURCE_SDMMC4_SDMMC4_CLK_DIVISOR = 0, 8;
    CLK_SOURCE_SDMMC3_SDMMC3_CLK_DIVISOR = 0, 8;

    CLK_SOURCE_UARTA_UARTA_CLK_SRC: I2cClockSource = 29;
    CLK_SOURCE_UARTB_UARTB_CLK_SRC: I2cClockSource = 29;
    CLK_SOURCE_UARTC_UARTC_CLK_SRC: I2cClockSource = 29;

    CLK_SOURCE_VI_VI_CLK_SRC: ClkSourceViClkSrc = 29;

    CLK_SOURCE_HOST1X_HOST1X_CLK_SRC: ClkSourceHost1xClkSrc = 29;

    CLK_SOURCE_EMC_EMC_2X_CLK_DIVISOR = 0, 8;
    CLK_SOURCE_EMC_EMC_2X_CLK_SRC: ClkSourceEmc2xClkSrc = 29;

    CLK_SOURCE_NVENC_NVENC_CLK_SRC: ClkSourceNvencClkSrc = 29;

    CLK_SOURCE_CSITE_CSITE_CLK_SRC: ClkSourceCsiteClkSrc = 29;

    CLK_SOURCE_TSEC_TSEC_CLK_SRC: ClkSourceTsecClkSrc = 29;

    CLK_SOURCE_SE_SE_CLK_SRC: ClkSourceSeClkSrc = 29;
    CLK_SOURCE_SE_CLK_LOCK: Switch = 8;

    CLK_SOURCE_SOR1_SOR1_CLK_SEL0: ClkSourceSor1ClkSel0 = 14;
    CLK_SOURCE_SOR1_SOR1_CLK_SEL1: ClkSourceSor1ClkSel1 = 15;

    CLK_SOURCE_SOR1_SOR1_CLK_SRC: ClkSourceSor1ClkSrc = 29;

    CLK_SOURCE_MSELECT_MSELECT_CLK_SRC: ClkSourceMselectClkSrc = 29;
    CLK_SOURCE_MSELECT_MSELECT_CLK_DIVISOR = 0, 8;

    CLK_SOURCE_ACTMON_ACTMON_CLK_SRC: ClkSourceActmonClkSrc = 29;

    CLK_SOURCE_DSIA_LP_DSIA_LP_CLK_DIVISOR = 0, 8;
    CLK_SOURCE_DSIA_LP_DSIA_LP_CLK_SRC: ClkSourceDsiaLpClkSrc = 29;

    CLK_SOURCE_DVFS_REF_DVFS_REF_DIVISOR = 0, 8;
    CLK_SOURCE_DVFS_REF_DVFS_REF_CLK_SRC: I2cClockSource = 29;

    CLK_SOURCE_DVFS_SOC_DVFS_SOC_DIVISOR = 0, 8;
    CLK_SOURCE_DVFS_SOC_DVFS_SOC_CLK_SRC: I2cClockSource = 29;

    CLK_SOURCE_UART_FST_MIPI_CAL_UART_FST_MIPI_CAL_CLK_DIVISOR = 0, 8;
    CLK_SOURCE_UART_FST_MIPI_CAL_UART_FST_MIPI_CAL_CLK_SRC: ClkSourceUartFstMipiCalClkSrc = 29;

    CLK_SOURCE_LEGACY_TM_CLK_DIVISOR = 0, 8;
    CLK_SOURCE_LEGACY_TM_CLK_SRC: ClkSourceLegacyTmClkSrc = 29;

    RST_DEV_L_SET_SET_COP_RST: Switch = 1;

    RST_DEV_L_CLR_CLR_COP_RST: Switch = 1;

    RST_CPUG_CMPLX_CLR_CLR_CPURESET0: Switch = 0;
    RST_CPUG_CMPLX_CLR_CLR_CPURESET1: Switch = 1;
    RST_CPUG_CMPLX_CLR_CLR_CPURESET2: Switch = 2;
    RST_CPUG_CMPLX_CLR_CLR_CPURESET3: Switch = 3;
    RST_CPUG_CMPLX_CLR_CLR_CORERESET0: Switch = 16;
    RST_CPUG_CMPLX_CLR_CLR_CORERESET1: Switch = 17;
    RST_CPUG_CMPLX_CLR_CLR_CORERESET2: Switch = 18;
    RST_CPUG_CMPLX_CLR_CLR_CORERESET3: Switch = 19;
    RST_CPUG_CMPLX_CLR_CLR_L2RESET: Switch = 24;
    RST_CPUG_CMPLX_CLR_CLR_NONCPURESET: Switch = 29;
    RST_CPUG_CMPLX_CLR_CLR_PRESETDBG: Switch = 30;
}

values! {
    pub enum SclkSource {
        Clkm, PllcOut1, Pllc4Out3pllpOut4, PllpOut0, PllpOut2, Pllc4Out1pllcOut0, ClkSclks,
        Pllc4Out2,
    }

    pub enum SclkBurst { Nop, Burst }

    pub enum BurstState {
        Stdby, Idle, Run, Rsvd3, Irq, Rsvd5, Rsvd6, Rsvd7, Fiq, Rsvd9, Rsvd10, Rsvd11, Rsvd12,
        Rsvd13, Rsvd14, Rsvd15,
    }

    pub enum SclkDividerIrq { Nop, Disable }

    pub enum OscCtrlOscFreq {
        Osc13, Osc16p8, Rsvd2, Rsvd3, Osc19p2, Osc38p4, Rsvd6, Rsvd7, Osc12, Osc48, Rsvd10, Rsvd11,
        Osc26, Rsvd13, Rsvd14, Rsvd15,
    }

    pub enum PllLock { NotLock, Lock }

    pub enum PllReference { RefEnable, RefDisable }

    pub enum PllcOutPllcOut1Rstn { ResetEnable, ResetDisable }

    pub enum PlldBaseCsiClkSrc { Brick, PllD }

    pub enum CclkDividerIrq { NoImpact, Disable }

    pub enum CclkSource {
        Clkm, Rsvd1, Clks, Rsvd3, PllpOut0, PllpOut4, Rsvd6, Rsvd7, PllxOut0Lj, DvfsCpuClk, Rsvd10,
        Rsvd11, Rsvd12, Rsvd13, PllxOut0, DvfsCpuClkLj,
    }

    pub enum SpareReg0ClkMDivisor { ClkMDivisor1, ClkMDivisor2, ClkMDivisor3, ClkMDivisor4 }

    pub enum Pllc4BasePllc4Lock { NotLock, LockFeqAndPhase }

    pub enum I2cClockSource {
        PllpOut0, Pllc2Out0, PllcOut0, Pllc4Out0, Reserved4, Pllc4Out1, ClkM, Pllc4Out2,
    }

    pub enum ClkSourceSdmmc1ClkSrc {
        PllpOut0, PllaOut, PllcOut0, Pllc4Out2, PllmOut0, PlleOut0, ClkM, Pllc4Out0,
    }

    pub enum Sdmmc24ClockSource {
        PllpOut0, Pllc4Out2Lj, Pllc4Out0Lj, Pllc4Out2, Pllc4Out1, Pllc4Out1Lj, ClkM, Pllc4Out0,
    }

    pub enum ClkSourceSdmmc3ClkSrc {
        PllpOut0, PllaOut, PllcOut0, Pllc4Out2, Pllc4Out1, PlleOut0, ClkM, Pllc4Out0,
    }

    pub enum ClkSourceSdmmcxClkSrc {
        PllpOut0, Rsvd1, Rsvd2, Pllc4Out2, Rsvd4, Rsvd5, ClkM, Pllc4Out0,
    }

    pub enum ClkSourceViClkSrc {
        Reserved0, Pllc2Out0, PllcOut, Pllc3Out0, PllpOut0, ClkM, Plla1Out0, Pllc4Out0,
    }

    pub enum ClkSourceHost1xClkSrc {
        Pllc4Out1, Pllc2Out0, PllcOut0, Pllc4Out2, PllpOut0, ClkM, PllaOut0, Pllc4Out0,
    }

    pub enum ClkSourceEmc2xClkSrc {
        PllmOut0, PllcOut0, PllpOut0, ClkM, PllmUd, PllmbUd, PllmbOut0, PllpUd,
    }

    pub enum ClkSourceNvencClkSrc {
        Reserved0, Pllc2Out0, PllcOut0, Pllc3Out0, PllpOut0, Reserved5, Plla1Out0, ClkM,
    }

    pub enum ClkSourceCsiteClkSrc {
        PllpOut0, Pllc2Out0, PllcOut0, Pllc3Out0, PllrefeOut1, Plla1Out0, ClkM, Pllc4Out0,
    }

    pub enum ClkSourceTsecClkSrc {
        PllpOut0, Pllc2Out0, PllcOut0, Pllc3Out0, Reserved4, Plla1Out0, ClkM, Pllc4Out0,
    }

    pub enum ClkSourceSeClkSrc {
        PllpOut0, Pllc2Out0, PllcOut0, Pllc3Out0, Rsvd4, Plla1Out0, ClkM, Pllc4Out0,
    }

    pub enum ClkSourceSor1ClkSel0 { Mux, Sor1BrickOutput }

    pub enum ClkSourceSor1ClkSel1 { SafeClock, Sor1ClockSwitch }

    pub enum ClkSourceSor1ClkSrc {
        PllpOut0, Reserved1, PlldOut0, Reserved3, Reserved4, Plld2Out0, ClkM, Reserved7,
    }

    pub enum ClkSourceMselectClkSrc {
        PllpOut0, Pllc2Out0, PllcOut0, Pllc4Out2, Pllc4Out1, ClkS, ClkM, Pllc4Out0,
    }

    pub enum ClkSourceActmonClkSrc {
        PllpOut0, Pllc2Out0, PllcOut0, Pllc4Out0, ClkS, Pllc4Out1, ClkM, Pllc4Out2,
    }

    pub enum ClkSourceDsiaLpClkSrc {
        PllpOut0, Rsvd1, PllcOut0, Pllc4Out0, Pllc4Out1, Pllc4Out2, ClkM, Rsvd7,
    }

    pub enum ClkSourceUartFstMipiCalClkSrc {
        PllpOut3, PllcOut0, Pllc2Out0_2, Rsvd3, Pllc2Out0_4, Rsvd5, ClkM, Rsvd7,
    }

    pub enum ClkSourceLegacyTmClkSrc {
        PllpOut3, PllcOut0, Pllc2Out0, ClkM, PllpOut0, Pllc4Out0, Pllc4Out1, Pllc4Out2,
    }
}

/// A group of up to 32 devices with common clock and reset registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bank {
    L,
    H,
    U,
    V,
    W,
    X,
    Y,
}

impl Bank {
    /// Returns the register with a set bit for each device in reset.
    pub const fn reset(self) -> Register<ClkRst> {
        match self {
            Self::L => RST_DEVICES_L,
            Self::H => RST_DEVICES_H,
            Self::U => RST_DEVICES_U,
            Self::V => RST_DEVICES_V,
            Self::W => RST_DEVICES_W,
            Self::X => RST_DEVICES_X,
            Self::Y => RST_DEVICES_Y,
        }
    }

    /// Returns the register that puts devices into reset.
    pub const fn reset_set(self) -> Register<ClkRst> {
        match self {
            Self::L => RST_DEV_L_SET,
            Self::H => RST_DEV_H_SET,
            Self::U => RST_DEV_U_SET,
            Self::V => RST_DEV_V_SET,
            Self::W => RST_DEV_W_SET,
            Self::X => RST_DEV_X_SET,
            Self::Y => RST_DEV_Y_SET,
        }
    }

    /// Returns the register that takes devices out of reset.
    pub const fn reset_clear(self) -> Register<ClkRst> {
        match self {
            Self::L => RST_DEV_L_CLR,
            Self::H => RST_DEV_H_CLR,
            Self::U => RST_DEV_U_CLR,
            Self::V => RST_DEV_V_CLR,
            Self::W => RST_DEV_W_CLR,
            Self::X => RST_DEV_X_CLR,
            Self::Y => RST_DEV_Y_CLR,
        }
    }

    /// Returns the register with a set bit for each device with a running clock.
    pub const fn clock(self) -> Register<ClkRst> {
        match self {
            Self::L => CLK_OUT_ENB_L,
            Self::H => CLK_OUT_ENB_H,
            Self::U => CLK_OUT_ENB_U,
            Self::V => CLK_OUT_ENB_V,
            Self::W => CLK_OUT_ENB_W,
            Self::X => CLK_OUT_ENB_X,
            Self::Y => CLK_OUT_ENB_Y,
        }
    }

    /// Returns the register that starts clocks.
    pub const fn clock_set(self) -> Register<ClkRst> {
        match self {
            Self::L => CLK_ENB_L_SET,
            Self::H => CLK_ENB_H_SET,
            Self::U => CLK_ENB_U_SET,
            Self::V => CLK_ENB_V_SET,
            Self::W => CLK_ENB_W_SET,
            Self::X => CLK_ENB_X_SET,
            Self::Y => CLK_ENB_Y_SET,
        }
    }

    /// Returns the register that stops clocks.
    pub const fn clock_clear(self) -> Register<ClkRst> {
        match self {
            Self::L => CLK_ENB_L_CLR,
            Self::H => CLK_ENB_H_CLR,
            Self::U => CLK_ENB_U_CLR,
            Self::V => CLK_ENB_V_CLR,
            Self::W => CLK_ENB_W_CLR,
            Self::X => CLK_ENB_X_CLR,
            Self::Y => CLK_ENB_Y_CLR,
        }
    }
}

/// The place of a device in the clock and reset registers.
///
/// Its field is the same in all registers of its bank.
///
/// ```
/// use ams_reg::Registers;
/// use ams_tegra::Switch;
/// use ams_tegra::clkrst::{ClkRst, Device, RST_DEV_L_CLR};
///
/// fn start_display(clkrst: &impl Registers<ClkRst>) {
///     let devices = Device::HOST1X.value(Switch::Enable) | Device::DISP1.value(Switch::Enable);
///     clkrst.write_fields(RST_DEV_L_CLR, devices);
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "CLK_RST_FOREACH_DEVICE")]
pub struct Device {
    bank: Bank,
    field: Field<ClkRst, Switch>,
}

impl Device {
    pub const CPU: Self = Self::new(Bank::L, 0);
    pub const RTC: Self = Self::new(Bank::L, 4);
    pub const TMR: Self = Self::new(Bank::L, 5);
    pub const GPIO: Self = Self::new(Bank::L, 8);
    pub const SDMMC2: Self = Self::new(Bank::L, 9);
    pub const SDMMC1: Self = Self::new(Bank::L, 14);
    pub const SDMMC4: Self = Self::new(Bank::L, 15);
    pub const USBD: Self = Self::new(Bank::L, 22);
    pub const DISP1: Self = Self::new(Bank::L, 27);
    pub const HOST1X: Self = Self::new(Bank::L, 28);
    pub const CACHE2: Self = Self::new(Bank::L, 31);

    pub const MEM: Self = Self::new(Bank::H, 0);
    pub const AHBDMA: Self = Self::new(Bank::H, 1);
    pub const APBDMA: Self = Self::new(Bank::H, 2);
    pub const PMC: Self = Self::new(Bank::H, 6);
    pub const FUSE: Self = Self::new(Bank::H, 7);
    pub const KFUSE: Self = Self::new(Bank::H, 8);
    pub const I2C5: Self = Self::new(Bank::H, 15);
    pub const DSI: Self = Self::new(Bank::H, 16);
    pub const MIPI_CAL: Self = Self::new(Bank::H, 24);
    pub const EMC: Self = Self::new(Bank::H, 25);
    pub const USB2: Self = Self::new(Bank::H, 26);

    pub const SDMMC3: Self = Self::new(Bank::U, 5);
    pub const CSITE: Self = Self::new(Bank::U, 9);
    pub const IRAMA: Self = Self::new(Bank::U, 20);
    pub const IRAMB: Self = Self::new(Bank::U, 21);
    pub const IRAMC: Self = Self::new(Bank::U, 22);
    pub const IRAMD: Self = Self::new(Bank::U, 23);
    pub const CRAM2: Self = Self::new(Bank::U, 24);

    pub const CPUG: Self = Self::new(Bank::V, 0);
    pub const MSELECT: Self = Self::new(Bank::V, 3);
    pub const AHUB: Self = Self::new(Bank::V, 10);
    pub const APB2APE: Self = Self::new(Bank::V, 11);
    pub const SPDIF_DOUBLER: Self = Self::new(Bank::V, 22);
    pub const ACTMON: Self = Self::new(Bank::V, 23);
    pub const TZRAM: Self = Self::new(Bank::V, 30);
    pub const SE: Self = Self::new(Bank::V, 31);

    pub const PCIERX0: Self = Self::new(Bank::W, 2);
    pub const PCIERX1: Self = Self::new(Bank::W, 3);
    pub const PCIERX2: Self = Self::new(Bank::W, 4);
    pub const PCIERX3: Self = Self::new(Bank::W, 5);
    pub const PCIERX4: Self = Self::new(Bank::W, 6);
    pub const PCIERX5: Self = Self::new(Bank::W, 7);
    pub const DSIA_LP: Self = Self::new(Bank::W, 19);
    pub const ENTROPY: Self = Self::new(Bank::W, 21);
    pub const DVFS: Self = Self::new(Bank::W, 27);
    pub const MC1: Self = Self::new(Bank::W, 30);

    pub const MC_CAPA: Self = Self::new(Bank::X, 7);
    pub const MC_CBPA: Self = Self::new(Bank::X, 8);
    pub const MC_CPU: Self = Self::new(Bank::X, 9);
    pub const MC_BBC: Self = Self::new(Bank::X, 10);
    pub const EMC_DLL: Self = Self::new(Bank::X, 14);
    pub const UART_FST_MIPI_CAL: Self = Self::new(Bank::X, 17);
    pub const VIC: Self = Self::new(Bank::X, 18);
    pub const GPU: Self = Self::new(Bank::X, 24);
    pub const DBGAPB: Self = Self::new(Bank::X, 25);
    pub const PLLG_REF: Self = Self::new(Bank::X, 29);

    pub const LEGACY_TM: Self = Self::new(Bank::Y, 1);
    pub const APE: Self = Self::new(Bank::Y, 6);
    pub const MC_CCPA: Self = Self::new(Bank::Y, 8);
    pub const MC_CDPA: Self = Self::new(Bank::Y, 9);
    pub const PLLP_OUT_CPU: Self = Self::new(Bank::Y, 31);

    /// Creates a device from its bank and its bit there.
    pub const fn new(bank: Bank, index: u32) -> Self {
        Self {
            bank,
            field: Field::new(index, 1),
        }
    }

    pub const fn bank(self) -> Bank {
        self.bank
    }

    pub const fn field(self) -> Field<ClkRst, Switch> {
        self.field
    }

    pub fn value(self, value: Switch) -> FieldSet<ClkRst> {
        self.field.value(value)
    }
}
