// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The first code that a core runs after a reset, when the monitor is in memory
//! already.
//!
//! It is a part of the monitor, but it runs without address translation. So it
//! is a program of its own, which cannot use anything of the monitor by
//! accident.

#![no_std]
#![no_main]

#[path = "../common/physical.rs"]
mod physical;

use core::arch::{asm, global_asm};
use core::ptr;
use core::sync::atomic::AtomicU64;

use ams_exo_arch::core::synchronize_data;
use ams_exo_arch::translation;
use ams_exo_boot::layout::{
    PHYSICAL_DEVICE_MEMORY_CONTROLLER, PHYSICAL_TZRAM_L1_PAGE_TABLE,
    PHYSICAL_TZRAM_L2L3_PAGE_TABLE, PHYSICAL_TZRAM_VOLATILE_DATA, VIRTUAL_TZRAM_VOLATILE_DATA,
};
use ams_exo_boot::stack;
use ams_reg::Mmio;
use exosphere_program::page_tables::PageTables;
use exosphere_program::{WAKE_ENTRY, WARM_START_LOCK_OFFSET, is_exit_from_sleep};

// The cores share one stack here, and only one of them can use it at a time.
// Exclusive memory accesses do not work without address translation, so the lock
// is Lamport's bakery algorithm. Each core has a byte: bit 7 says that it is
// about to take a ticket, and the other bits are its ticket. The core opens the
// lock when it does not need the stack any more, which is in the monitor.
global_asm!(
    ".section .text.start, \"ax\"",
    ".global _start",
    "_start:",
    "b 10f",
    ".org {lock_offset}",
    "9: .zero 4 * 64",
    "10: msr daifset, #0xF",
    "bl {prepare_core}",
    "adr x0, 9b",
    "mrs x8, mpidr_el1",
    "and x8, x8, #3",
    "add x7, x0, x8, lsl #6",
    "ldrb w2, [x7]",
    "orr w2, w2, #0x80",
    "strb w2, [x7]",
    // The new ticket is one more than the highest one, so at most 4.
    "mov w2, #0",
    "mov w3, #0",
    "1: add x5, x0, x3, lsl #6",
    "ldrb w4, [x5]",
    "and w4, w4, #0x7F",
    "cmp w4, w2",
    "csel w2, w4, w2, hi",
    "add w3, w3, #1",
    "cmp w3, #4",
    "b.ne 1b",
    "add w2, w2, #1",
    "strb w2, [x7]",
    "dsb sy",
    "sev",
    // Lower tickets go first, and lower cores if two have the same ticket.
    "mov w3, #0",
    "2: add x5, x0, x3, lsl #6",
    "sevl",
    "3: wfe",
    "ldrb w4, [x5]",
    "tbnz w4, #7, 3b",
    "sevl",
    "4: wfe",
    "ldrb w4, [x5]",
    "ands w4, w4, #0x7F",
    "b.eq 5f",
    "cmp w2, w4",
    "b.hi 4b",
    "ccmp w8, w3, #0, eq",
    "b.hi 4b",
    "5: add w3, w3, #1",
    "cmp w3, #4",
    "b.ne 2b",
    "dmb sy",
    "msr spsel, #1",
    "ldr x20, ={stack}",
    "mov sp, x20",
    "bl {prepare_memory}",
    "bl {enable_translation}",
    "ldr x16, ={monitor}",
    "br x16",
    ".ltorg",
    lock_offset = const WARM_START_LOCK_OFFSET,
    prepare_core = sym ams_exo_arch::start::prepare_core,
    stack = const stack::WARMBOOT - VIRTUAL_TZRAM_VOLATILE_DATA.start()
        + PHYSICAL_TZRAM_VOLATILE_DATA.start(),
    prepare_memory = sym prepare_memory,
    enable_translation = sym physical::enable_translation,
    monitor = const WAKE_ENTRY,
);

#[doc(alias = "SetupSocDmaControllersCpuMemoryControllersEnableMmuWarmboot")]
extern "C" fn prepare_memory() {
    // SAFETY: Without address translation, the memory controller is at its
    // physical address. The program only reads it.
    let memory_controller =
        unsafe { Mmio::new(PHYSICAL_DEVICE_MEMORY_CONTROLLER.start() as usize) };
    if is_exit_from_sleep(&memory_controller) {
        // SAFETY: All cores were off, and this is the first one.
        unsafe { physical::setup_dma_controllers() };
    }

    let l1 = ptr::with_exposed_provenance(PHYSICAL_TZRAM_L1_PAGE_TABLE.start() as usize);
    let l2_l3 = ptr::with_exposed_provenance(PHYSICAL_TZRAM_L2L3_PAGE_TABLE.start() as usize);
    // SAFETY: The monitor has left its table there, and all cores use it like
    // this.
    let l1 = unsafe { &*l1 };
    // SAFETY: As above.
    let l2_l3 = unsafe { &*l2_l3 };
    let tables = PageTables::new(l1, l2_l3);
    // The caches of this core are off, but those of the other cores are on.
    let entries = tables.physical_tzram_entries();
    entries.into_iter().for_each(drop_from_cache);
    tables.map_physical_tzram();
    entries.into_iter().for_each(drop_from_cache);
    translation::synchronize();
}

/// Writes entries from the caches to memory and drops them.
#[doc(alias = "FlushDataCacheLine")]
#[doc(alias = "InvalidateDataCacheLine")]
fn drop_from_cache(entries: &[AtomicU64]) {
    const LINE_SIZE: usize = 64;
    for line in entries.chunks(LINE_SIZE / size_of::<u64>()) {
        // SAFETY: This keeps what is in the table.
        unsafe { asm!("dc civac, {}", in(reg) line.as_ptr(), options(nostack, preserves_flags)) };
    }
    synchronize_data();
}
