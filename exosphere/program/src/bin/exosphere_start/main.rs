// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The first code of the monitor. It builds the page tables and turns the
//! address translation on.
//!
//! The boot loader has put it into IRAM. The monitor clears it later.

#![no_std]
#![no_main]

#[path = "../common/physical.rs"]
mod physical;

use core::arch::global_asm;
use core::mem::offset_of;
use core::ptr;

use ams_exo_boot::SecureMonitorParameters;
use ams_exo_boot::layout::{
    PHYSICAL_DEVICE_BOOTLOADER_PARAMS, PHYSICAL_DEVICE_TIMER, PHYSICAL_TZRAM_BOOT_CODE,
    PHYSICAL_TZRAM_L1_PAGE_TABLE, PHYSICAL_TZRAM_L2L3_PAGE_TABLE,
};
use ams_exo_boot::page_table::{L1Table, L2L3Table, map_monitor};
use ams_exo_soc::SystemTimer;
use ams_reg::Mmio;
use ams_util::Timer;
use exosphere_program::BOOT_ENTRY;

global_asm!(
    ".section .text.start, \"ax\"",
    ".global _start",
    "_start:",
    "msr daifset, #0xF",
    "ldr x20, ={stack}",
    "mov sp, x20",
    "bl {initialize}",
    "bl {enable_translation}",
    "ldr x16, ={monitor}",
    "br x16",
    ".ltorg",
    stack = const PHYSICAL_TZRAM_BOOT_CODE.start() + PHYSICAL_TZRAM_BOOT_CODE.size() / 4,
    initialize = sym initialize,
    enable_translation = sym physical::enable_translation,
    monitor = const BOOT_ENTRY,
);

#[doc(alias = "Initialize")]
extern "C" fn initialize() {
    // SAFETY: Without address translation, the timer is at its physical address.
    // The program only reads it.
    let timer = SystemTimer::new(unsafe { Mmio::new(PHYSICAL_DEVICE_TIMER.start() as usize) });
    let start_time = PHYSICAL_DEVICE_BOOTLOADER_PARAMS.start() as usize
        + offset_of!(SecureMonitorParameters, secmon_start_time);
    let start_time = ptr::with_exposed_provenance_mut::<u32>(start_time);
    // SAFETY: The boot loader keeps this memory for the parameters. It does not
    // write to this field.
    unsafe { start_time.write_volatile(timer.now_us()) };

    // SAFETY: The core has just started, and it is the only one.
    unsafe { physical::setup_dma_controllers() };

    let l1 = ptr::with_exposed_provenance_mut(PHYSICAL_TZRAM_L1_PAGE_TABLE.start() as usize);
    let l2_l3 = ptr::with_exposed_provenance_mut(PHYSICAL_TZRAM_L2L3_PAGE_TABLE.start() as usize);
    // SAFETY: This part of the TZRAM is for the table, and nothing uses it yet.
    let l1: &mut L1Table = unsafe { zeroed_table(l1) };
    // SAFETY: As above.
    let l2_l3: &mut L2L3Table = unsafe { zeroed_table(l2_l3) };
    map_monitor(l1, l2_l3);
}

/// # Safety
///
/// The memory must be free, and `T` must be valid with all bits clear.
unsafe fn zeroed_table<T>(table: *mut T) -> &'static mut T {
    // SAFETY: The caller promises that the memory is free.
    unsafe { table.write_bytes(0, 1) };
    // SAFETY: The table is initialized now, and nobody else has it.
    unsafe { &mut *table }
}
