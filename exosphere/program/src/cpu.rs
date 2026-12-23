// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! System register values of the Cortex-A57, and the state of the cores.

use ams_exo_boot::ErrorInfo;
use ams_exo_boot::page_table::MEMORY_ATTRIBUTES;

use crate::Monitor;
use crate::platform::Platform;

pub const CORE_COUNT: usize = 4;

/// The values that the monitor gives to system registers.
pub mod system_registers {
    use super::MEMORY_ATTRIBUTES;

    /// Streaming enhancement for non-cacheable memory, and no `dmb` for a load
    /// that passes another one.
    pub const CPUACTLR_EL1: u64 = 1 << 24 | 1 << 59;
    /// Takes part in coherency. The prefetch distances are at their maximum.
    pub const CPUECTLR_EL1: u64 = 1 << 6 | 3 << 32 | 3 << 35;

    /// The lower levels are not secure. FIQs and external aborts go to the
    /// monitor, which does not run code from memory that is not secure.
    pub const SCR_EL3: u64 = SCR_NS | SCR_FIQ | SCR_EA | SCR_FW | SCR_AW | SCR_SIF | SCR_RW;
    const SCR_NS: u64 = 1 << 0;
    const SCR_FIQ: u64 = 1 << 2;
    pub const SCR_EA: u64 = 1 << 3;
    const SCR_FW: u64 = 1 << 4;
    const SCR_AW: u64 = 1 << 5;
    const SCR_SIF: u64 = 1 << 9;
    const SCR_RW: u64 = 1 << 10;

    /// Addresses have 33 bits, pages have 4 KiB, and the page table walks are
    /// cacheable and inner shareable.
    pub const TCR_EL3: u64 = 0x8080_0000 | 31 | 1 << 8 | 1 << 10 | 3 << 12 | 1 << 16;
    pub const CPTR_EL3: u64 = 0;
    pub const MAIR_EL3: u64 = MEMORY_ATTRIBUTES;

    const SCTLR_M: u64 = 1 << 0;
    const SCTLR_C: u64 = 1 << 2;
    const SCTLR_SA: u64 = 1 << 3;
    const SCTLR_SA0: u64 = 1 << 4;
    const SCTLR_CP15BEN: u64 = 1 << 5;
    const SCTLR_I: u64 = 1 << 12;
    const SCTLR_NTWI: u64 = 1 << 16;
    const SCTLR_NTWE: u64 = 1 << 18;
    const SCTLR_EL2_EL3_RES1: u64 = 0x30C5_0830;

    /// The address translation and the caches are on. The stack alignment is
    /// not checked.
    pub const SCTLR_EL3: u64 = (SCTLR_EL2_EL3_RES1 | SCTLR_M | SCTLR_C | SCTLR_I) & !SCTLR_SA;
    pub const SCTLR_EL2: u64 = SCTLR_EL2_EL3_RES1 | SCTLR_SA;
    pub const SCTLR_EL1: u64 =
        0x30D0_0800 | SCTLR_SA | SCTLR_SA0 | SCTLR_CP15BEN | SCTLR_NTWI | SCTLR_NTWE;

    /// Lets the lower levels use the control registers of the core and of the
    /// L2 cache.
    pub const ACTLR_EL2_EL3: u64 = 1 << 0 | 1 << 1 | 1 << 4 | 1 << 5 | 1 << 6;
    /// EL1 runs in AArch64 state.
    pub const HCR_EL2: u64 = 1 << 31;
    /// Lets EL1 use the physical counter and its timer.
    pub const CNTHCTL_EL2: u64 = 1 << 0 | 1 << 1;
    pub const DACR32_EL2: u64 = 0xFFFF_FFFF;

    /// The kernel starts at EL1 with its own stack pointer and with all
    /// exceptions masked.
    pub const SPSR_EL3: u64 = 0x3C5;
}

/// The debug registers that a core loses when it is off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DebugRegisters {
    pub osdtrrx_el1: u32,
    pub osdtrtx_el1: u32,
    pub mdscr_el1: u32,
    pub oseccr_el1: u32,
    pub mdccint_el1: u32,
    pub dbgclaimclr_el1: u32,
    pub dbgvcr32_el2: u32,
    pub sder32_el3: u32,
    pub mdcr_el2: u32,
    pub mdcr_el3: u32,
    pub spsr_el3: u32,
}

/// Where a core starts in the normal world, and with which argument.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EntryContext {
    pub argument: u64,
    pub address: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CoreContext {
    pub entry: EntryContext,
    pub is_on: bool,
    pub is_reset_expected: bool,
    pub debug_registers: Option<DebugRegisters>,
}

impl CoreContext {
    pub const EMPTY: Self = Self {
        entry: EntryContext {
            argument: 0,
            address: 0,
        },
        is_on: false,
        is_reset_expected: false,
        debug_registers: None,
    };
}

impl<P: Platform> Monitor<P> {
    #[doc(alias = "SetEntryContext")]
    pub(crate) fn set_entry_context(&mut self, core: usize, entry: EntryContext) {
        self.cores[core].entry = entry;
    }

    /// Returns where this core goes when it leaves the monitor for the first
    /// time, and marks it as running.
    ///
    /// # Panics
    ///
    /// Panics if the core has no entry point, or if it runs already.
    #[doc(alias = "GetEntryContext")]
    pub fn take_entry_context(&mut self) -> EntryContext {
        let core = self.platform.current_core();
        let context = &mut self.cores[core];
        if context.entry.address == 0 || context.is_on {
            self.fail(ErrorInfo::INVALID_CORE_CONTEXT, "invalid core context");
        }
        context.is_on = true;
        core::mem::take(&mut context.entry)
    }
}

#[cfg(test)]
mod tests {
    use super::system_registers::*;
    use super::*;
    use crate::testing::Setup;

    #[test]
    #[should_panic(expected = "invalid core context")]
    fn a_core_starts_once() {
        let mut setup = Setup::erista();
        let entry = EntryContext {
            argument: 1,
            address: 0x8000_0000,
        };
        setup.monitor.set_entry_context(0, entry);
        assert_eq!(setup.monitor.take_entry_context(), entry);
        setup.monitor.set_entry_context(0, entry);
        setup.monitor.take_entry_context();
    }

    #[test]
    fn has_the_register_values_of_upstream() {
        assert_eq!(CPUACTLR_EL1, 0x0800_0000_0100_0000);
        assert_eq!(CPUECTLR_EL1, 0x1B_0000_0040);
        assert_eq!(SCR_EL3, 0x63D);
        assert_eq!(TCR_EL3, 0x8081_351F);
        assert_eq!(SCTLR_EL3, 0x30C5_1835);
        assert_eq!(SCTLR_EL2, 0x30C5_0838);
        assert_eq!(SCTLR_EL1, 0x30D5_0838);
        assert_eq!(ACTLR_EL2_EL3, 0x73);
    }
}
