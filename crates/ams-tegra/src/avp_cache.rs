// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The cache and MMU of the boot processor.
//!
//! Upstream's names have a `AVP_CACHE_` prefix.

use ams_reg::{fields, registers, values};

use crate::Switch;

pub const PHYSICAL_ADDRESS: usize = 0x50040000;

registers! {
    /// The cache and MMU of the boot processor.
    pub block AvpCache: 0x1000;

    CONFIG = 0x000;
    LOCK = 0x004;
    SIZE = 0x00C;
    LFSR = 0x010;
    TAG_STATUS = 0x014;
    CLKEN_OVERRIDE = 0x018;
    MAINT_0 = 0x020;
    MAINT_1 = 0x024;
    MAINT_2 = 0x028;
    INT_MASK = 0x040;
    INT_CLEAR = 0x044;
    INT_RAW_EVENT = 0x048;
    INT_STATUS = 0x04C;
    RB_CFG = 0x080;
    WB_CFG = 0x084;
    MMU_FALLBACK_ENTRY = 0x0A0;
    MMU_SHADOW_COPY_MASK_0 = 0x0A4;
    MMU_CFG = 0x0AC;
    MMU_CMD = 0x0B0;
    MMU_ABORT_STAT = 0x0B4;
    MMU_ABORT_ADDR = 0x0B8;
    MMU_ACTIVE_ENTRIES = 0x0BC;

    MMU_SHADOW_ENTRY_0_MIN_ADDR = 0x400;
    MMU_SHADOW_ENTRY_0_MAX_ADDR = 0x404;
    MMU_SHADOW_ENTRY_0_CFG = 0x408;

    MMU_SHADOW_ENTRY_1_MIN_ADDR = 0x410;
    MMU_SHADOW_ENTRY_1_MAX_ADDR = 0x414;
    MMU_SHADOW_ENTRY_1_CFG = 0x418;
}

fields! {
    AvpCache:

    CONFIG_ENABLE_CACHE: bool = 0;
    CONFIG_FORCE_WRITE_THROUGH: bool = 3;
    CONFIG_MMU_TAG_MODE: ConfigMmuTagMode = 8;
    CONFIG_DISABLE_WB: bool = 10;
    CONFIG_DISABLE_RB: bool = 11;
    CONFIG_TAG_CHECK_ABORT_ON_ERROR: bool = 14;

    MAINT_2_OPCODE = 0, 8;
    MAINT_2_WAY_BITMAP = 8, 4;

    INT_CLEAR_MAINTENANCE_DONE: bool = 0;

    INT_RAW_EVENT_MAINTENANCE_DONE: bool = 0;

    INT_STATUS_MAINTENANCE_DONE: bool = 0;

    MMU_FALLBACK_ENTRY_CACHED: Switch = 0;
    MMU_FALLBACK_ENTRY_EXE_ENA: Switch = 1;
    MMU_FALLBACK_ENTRY_RD_ENA: Switch = 2;
    MMU_FALLBACK_ENTRY_WR_ENA: Switch = 3;

    MMU_CFG_BLOCK_MAIN_ENTRY_WR: Switch = 0;
    MMU_CFG_SEQ_ENA: Switch = 1;
    MMU_CFG_TLB_ENA: Switch = 2;
    MMU_CFG_SEQ_CHECK_ALL_ENTRIES: Switch = 3;
    MMU_CFG_ABORT_MODE: MmuCfgAbortMode = 4;
    MMU_CFG_CLR_ABORT: MmuCfgClrAbort = 5;

    MMU_CMD_CMD: MmuCmd = 0;

    SHADOW_ENTRY_CFG_CACHED: Switch = 0;
    SHADOW_ENTRY_CFG_EXE_ENA: Switch = 1;
    SHADOW_ENTRY_CFG_RD_ENA: Switch = 2;
    SHADOW_ENTRY_CFG_WR_ENA: Switch = 3;
}

values! {
    pub enum ConfigMmuTagMode { Parallel, TagFirst, MmuFirst, Rsvd3 }

    pub enum MmuCfgAbortMode { StoreFirst, StoreLast }

    pub enum MmuCfgClrAbort { Nop, Clean }

    pub enum MmuCmd { Nop, Init, CopyShadow, Rsvd3 }
}

/// The value of [`MAINT_2_OPCODE`].
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "AVP_CACHE_MAINT_OPCODE")]
pub enum MaintenanceOpcode {
    Nop = 0,
    CleanPhy = 1,
    InvalidPhy = 2,
    CleanInvalidPhy = 3,
    CleanLine = 9,
    InvalidLine = 10,
    CleanInvalidLine = 11,
    CleanWay = 17,
    InvalidWay = 18,
    CleanInvalidWay = 19,
}
