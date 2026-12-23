// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Registers of the fuses.
//!
//! Upstream's names have a `FUSE_` prefix.

use ams_reg::{fields, registers, values};
use ams_tegra::Switch;

registers! {
    /// The fuse controller and the shadow registers of the fuses.
    pub block Fuse: 0x400;

    FUSECTRL = 0x000;
    FUSEADDR = 0x004;
    FUSERDATA = 0x008;
    FUSEWDATA = 0x00C;
    FUSETIME_RD1 = 0x010;
    FUSETIME_RD2 = 0x014;
    FUSETIME_PGM1 = 0x018;
    FUSETIME_PGM2 = 0x01C;
    PRIV2INTFC_START = 0x020;
    FUSEBYPASS = 0x024;
    PRIVATEKEYDISABLE = 0x028;
    DISABLEREGPROGRAM = 0x02C;
    WRITE_ACCESS_SW = 0x030;
    PWR_GOOD_SW = 0x034;
    PRIV2RESHIFT = 0x03C;
    FUSETIME_RD3 = 0x04C;
    PRIVATE_KEY0_NONZERO = 0x080;
    PRIVATE_KEY1_NONZERO = 0x084;
    PRIVATE_KEY2_NONZERO = 0x088;
    PRIVATE_KEY3_NONZERO = 0x08C;
    PRIVATE_KEY4_NONZERO = 0x090;
    PRODUCTION_MODE = 0x100;
    JTAG_SECUREID_VALID = 0x104;
    ODM_LOCK = 0x108;
    OPT_OPENGL_EN = 0x10C;
    SKU_INFO = 0x110;
    CPU_SPEEDO_0_CALIB = 0x114;
    CPU_IDDQ_CALIB = 0x118;
    OPT_FT_REV = 0x128;
    CPU_SPEEDO_1_CALIB = 0x12C;
    CPU_SPEEDO_2_CALIB = 0x130;
    SOC_SPEEDO_0_CALIB = 0x134;
    SOC_SPEEDO_1_CALIB = 0x138;
    SOC_SPEEDO_2_CALIB = 0x13C;
    SOC_IDDQ_CALIB = 0x140;
    FA = 0x148;
    RESERVED_PRODUCTION = 0x14C;
    HDMI_LANE0_CALIB = 0x150;
    HDMI_LANE1_CALIB = 0x154;
    HDMI_LANE2_CALIB = 0x158;
    HDMI_LANE3_CALIB = 0x15C;
    ENCRYPTION_RATE = 0x160;
    /// The first of 8 registers.
    PUBLIC_KEY = 0x164;
    TSENSOR1_CALIB = 0x184;
    TSENSOR2_CALIB = 0x188;
    OPT_CP_REV = 0x190;
    OPT_PFG = 0x194;
    TSENSOR0_CALIB = 0x198;
    FIRST_BOOTROM_PATCH_SIZE = 0x19C;
    SECURITY_MODE = 0x1A0;
    /// The first of 5 registers.
    PRIVATE_KEY = 0x1A4;
    ARM_JTAG_DIS = 0x1B8;
    BOOT_DEVICE_INFO = 0x1BC;
    RESERVED_SW = 0x1C0;
    OPT_VP9_DISABLE = 0x1C4;
    /// The first of 8 registers.
    RESERVED_ODM_0 = 0x1C8;
    OBS_DIS = 0x1E8;
    USB_CALIB = 0x1F0;
    SKU_DIRECT_CONFIG = 0x1F4;
    KFUSE_PRIVKEY_CTRL = 0x1F8;
    PACKAGE_INFO = 0x1FC;
    OPT_VENDOR_CODE = 0x200;
    OPT_FAB_CODE = 0x204;
    OPT_LOT_CODE_0 = 0x208;
    OPT_LOT_CODE_1 = 0x20C;
    OPT_WAFER_ID = 0x210;
    OPT_X_COORDINATE = 0x214;
    OPT_Y_COORDINATE = 0x218;
    OPT_SEC_DEBUG_EN = 0x21C;
    OPT_OPS_RESERVED = 0x220;
    GPU_IDDQ_CALIB = 0x228;
    TSENSOR3_CALIB = 0x22C;
    OPT_SAMPLE_TYPE = 0x244;
    OPT_SUBREVISION = 0x248;
    OPT_SW_RESERVED_0 = 0x24C;
    OPT_SW_RESERVED_1 = 0x250;
    TSENSOR4_CALIB = 0x254;
    TSENSOR5_CALIB = 0x258;
    TSENSOR6_CALIB = 0x25C;
    TSENSOR7_CALIB = 0x260;
    OPT_PRIV_SEC_EN = 0x264;
    FUSE2TSEC_DEBUG_DISABLE = 0x27C;
    TSENSOR_COMMON = 0x280;
    OPT_CP_BIN = 0x284;
    OPT_GPU_DISABLE = 0x288;
    OPT_FT_BIN = 0x28C;
    OPT_DONE_MAP = 0x290;
    APB2JTAG_DISABLE = 0x298;
    ODM_INFO = 0x29C;
    ARM_CRYPT_DE_FEATURE = 0x2A8;
    WOA_SKU_FLAG = 0x2C0;
    ECO_RESERVE_1 = 0x2C4;
    GCPLEX_CONFIG_FUSE = 0x2C8;
    PRODUCTION_MONTH = 0x2CC;
    RAM_REPAIR_INDICATOR = 0x2D0;
    TSENSOR9_CALIB = 0x2D4;
    VMIN_CALIBRATION = 0x2DC;
    AGING_SENSOR_CALIBRATION = 0x2E0;
    DEBUG_AUTHENTICATION = 0x2E4;
    SECURE_PROVISION_INDEX = 0x2E8;
    SECURE_PROVISION_INFO = 0x2EC;
    OPT_GPU_DISABLE_CP1 = 0x2F0;
    SPARE_ENDIS = 0x2F4;
    ECO_RESERVE_0 = 0x2F8;
    RESERVED_CALIB0 = 0x304;
    RESERVED_CALIB1 = 0x308;
    OPT_GPU_TPC0_DISABLE = 0x30C;
    OPT_GPU_TPC0_DISABLE_CP1 = 0x310;
    OPT_CPU_DISABLE = 0x314;
    OPT_CPU_DISABLE_CP1 = 0x318;
    TSENSOR10_CALIB = 0x31C;
    TSENSOR10_CALIB_AUX = 0x320;
    OPT_GPU_TPC0_DISABLE_CP2 = 0x338;
    OPT_GPU_TPC1_DISABLE = 0x33C;
    OPT_GPU_TPC1_DISABLE_CP1 = 0x340;
    OPT_GPU_TPC1_DISABLE_CP2 = 0x344;
    OPT_CPU_DISABLE_CP2 = 0x348;
    OPT_GPU_DISABLE_CP2 = 0x34C;
    USB_CALIB_EXT = 0x350;
    RESERVED_FIELD = 0x354;
    SPARE_REALIGNMENT_REG = 0x37C;
    /// The first of 32 registers.
    SPARE_BIT = 0x380;
    /// Only on Erista.
    DAC_CRT_CALIB = 0x11C;
    /// Only on Erista.
    DAC_HDTV_CALIB = 0x120;
    /// Only on Erista.
    DAC_SDTV_CALIB = 0x124;
    /// Only on Erista.
    RESERVED_PRODUCTION_WP = 0x144;
    /// Only on Erista.
    VSENSOR_CALIB = 0x18C;
    /// Only on Erista.
    NOR_INFO = 0x1EC;
    /// Only on Erista.
    SATA_CALIB = 0x224;
    /// Only on Erista.
    SKU_BOND_OUT_L = 0x230;
    /// Only on Erista.
    SKU_BOND_OUT_H = 0x234;
    /// Only on Erista.
    SKU_BOND_OUT_U = 0x238;
    /// Only on Erista.
    SKU_BOND_OUT_V = 0x23C;
    /// Only on Erista.
    SKU_BOND_OUT_W = 0x240;
    /// Only on Erista.
    PKC_DISABLE = 0x268;
    /// Only on Erista.
    OPT_RAM_SVOP_DP = 0x324;
    /// Only on Erista.
    OPT_RAM_SVOP_PDP = 0x328;
    /// Only on Erista.
    OPT_RAM_SVOP_REG = 0x32C;
    /// Only on Erista.
    OPT_RAM_SVOP_SP = 0x330;
    /// Only on Erista.
    OPT_RAM_SVOP_SMPDP = 0x334;
    /// Only on Erista.
    OPT_ECC_EN = 0x358;
    /// The first of 14 registers. Only on Mariko.
    RESERVED_ODM_8 = 0x098;
    /// The first of 4 registers. Only on Mariko.
    KEK = 0x0D0;
    /// The first of 4 registers. Only on Mariko.
    BEK = 0x0E0;
    /// The first of 3 registers. Only on Mariko.
    RESERVED_ODM_22 = 0x11C;
    /// Only on Mariko.
    RESERVED_ODM_25 = 0x144;
    /// Only on Mariko.
    OPT_SECURE_SCC_DIS = 0x18C;
    /// Only on Mariko.
    CLOCK_BONDOUT0 = 0x230;
    /// Only on Mariko.
    CLOCK_BONDOUT1 = 0x234;
    /// The first of 3 registers. Only on Mariko.
    RESERVED_ODM_26 = 0x238;
    /// Only on Mariko.
    BOOT_SECURITY_INFO = 0x268;
    /// Only on Mariko.
    RESERVED_ODM_29 = 0x294;
}

fields! {
    Fuse:

    FUSECTRL_CMD: Command = 0;
    /// See [`STATE_IDLE`].
    FUSECTRL_STATE = 16, 5;

    PRIVATEKEYDISABLE_PRIVATEKEYDISABLE_VAL_KEY: Visibility = 0;
    PRIVATEKEYDISABLE_TZ_STICKY_BIT_VAL: Visibility = 4;

    FUSEBYPASS_VAL: Switch = 0;
    DISABLEREGPROGRAM_VAL: Switch = 0;

    WRITE_ACCESS_SW_CTRL: Access = 0;
    WRITE_ACCESS_SW_STATUS: WriteStatus = 16;

    SECURITY_MODE_SECURITY_MODE: Switch = 0;
}

values! {
    pub enum Command { Idle, Read, Write, SenseCtrl }

    pub enum Visibility { Visible, Invisible }

    pub enum Access { ReadWrite, ReadOnly }

    pub enum WriteStatus { NoWrite, Write }
}

/// The [`FUSECTRL_STATE`] in which the controller takes commands.
#[doc(alias = "FUSE_FUSECTRL_STATE_IDLE")]
pub const STATE_IDLE: u32 = 4;
