// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the programs share that run before the address translation is on.

use core::arch::naked_asm;
use core::panic::PanicInfo;

use ams_exo_arch::cache;
use ams_exo_boot::layout::{PHYSICAL_TZRAM_L1_PAGE_TABLE, VIRTUAL_TZRAM_PROGRAM_EXCEPTION_VECTORS};
use ams_exo_soc::tsec::SecurityCoprocessor;
use ams_reg::Mmio;
use ams_tegra::{ahb_arbc, mselect};
use exosphere_program::cpu::system_registers::*;

const TSEC: usize = 0x5450_0000;
const KFUSE: usize = 0x7000_FC00;
const HOST1X: usize = 0x5000_0000;

/// Limits what other devices can do with memory. This is the first thing that a
/// core does when the console starts or wakes.
///
/// # Safety
///
/// The address translation and the caches must be off since the reset, and no
/// other core may run.
pub unsafe fn setup_dma_controllers() {
    // SAFETY: The caches were off, so they have nothing that is not in memory.
    unsafe { cache::invalidate_data() };
    cache::invalidate_instructions();

    // SAFETY: Without address translation, all devices are at their physical
    // addresses. No other core runs that could use them.
    let tsec = unsafe { Mmio::new(TSEC) };
    // SAFETY: As above.
    let kfuse = unsafe { Mmio::new(KFUSE) };
    // SAFETY: As above.
    let host1x = unsafe { Mmio::new(HOST1X) };
    // SAFETY: As above.
    let bus = unsafe { Mmio::new(ahb_arbc::PHYSICAL_ADDRESS) };
    // SAFETY: As above.
    let mselect = unsafe { Mmio::new(mselect::PHYSICAL_ADDRESS) };
    exosphere_program::setup_dma_controllers(
        &SecurityCoprocessor::new(tsec, kfuse, host1x),
        &bus,
        &mselect,
    );
}

/// Turns the address translation and the caches on. This does not use the
/// stack, because the caches can have old data for its addresses.
///
/// # Safety
///
/// The page tables must be complete, and must map the code that calls this at
/// its current address.
#[doc(alias = "SetupCpuMemoryControllersEnableMmu")]
#[unsafe(naked)]
pub unsafe extern "C" fn enable_translation() {
    naked_asm!(
        "ldr x0, ={cpuactlr}",
        "msr s3_1_c15_c2_0, x0",
        "ldr x0, ={cpuectlr}",
        "msr s3_1_c15_c2_1, x0",
        "isb",
        "ldr x0, ={scr}",
        "msr scr_el3, x0",
        "ldr x0, ={table}",
        "msr ttbr0_el3, x0",
        "ldr x0, ={tcr}",
        "msr tcr_el3, x0",
        "ldr x0, ={cptr}",
        "msr cptr_el3, x0",
        "ldr x0, ={mair}",
        "msr mair_el3, x0",
        "ldr x0, ={vectors}",
        "msr vbar_el3, x0",
        "isb",
        "dsb ish",
        "tlbi alle3is",
        "dsb ish",
        "isb",
        "ldr x0, ={sctlr}",
        "msr sctlr_el3, x0",
        "isb",
        "ret",
        ".ltorg",
        cpuactlr = const CPUACTLR_EL1,
        cpuectlr = const CPUECTLR_EL1,
        scr = const SCR_EL3,
        table = const PHYSICAL_TZRAM_L1_PAGE_TABLE.start(),
        tcr = const TCR_EL3,
        cptr = const CPTR_EL3,
        mair = const MAIR_EL3,
        vectors = const VIRTUAL_TZRAM_PROGRAM_EXCEPTION_VECTORS.start(),
        sctlr = const SCTLR_EL3,
    )
}

/// There is nothing that could help here, so the console stays off.
#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    ams_exo_arch::core::halt()
}
