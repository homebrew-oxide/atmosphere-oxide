// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Maintenance of the data caches.

use core::arch::asm;

use ams_kern_core::address::{PAGE_SIZE, VirtualAddress};

use super::cpu::{self, DATA_CACHE_LINE_SIZE};
use super::registers::{read_register, write_register};

#[derive(Clone, Copy)]
enum Operation {
    Store,
    Flush,
}

/// Applies an operation to all lines of a cache that this core uses. `level`
/// starts at zero.
#[doc(alias = "PerformCacheOperationBySetWayImpl")]
fn maintain_level(level: u64, operation: Operation) {
    let level = level << 1;
    let size = {
        let _guard = cpu::disable_interrupts();
        // SAFETY: This only selects what the next register describes. No interrupt
        // can change it in between.
        unsafe { write_register!(csselr_el1, level) };
        cpu::synchronize_instructions();
        read_register!(ccsidr_el1)
    };
    cpu::synchronize_data();

    let line_shift = (size & 0b111) + 4;
    let last_way = (size >> 3 & 0x3FF) as u32;
    let last_set = size >> 13 & 0x7FFF;
    let way_shift = last_way.leading_zeros();
    for way in 0..=u64::from(last_way) {
        for set in 0..=last_set {
            let line = way << way_shift | set << line_shift | level;
            match operation {
                // SAFETY: This only writes the line back to memory.
                Operation::Store => unsafe {
                    asm!("dc csw, {}", in(reg) line, options(nostack, preserves_flags))
                },
                // SAFETY: This writes the line back to memory before the cache
                // forgets it, so the program sees the same values.
                Operation::Flush => unsafe {
                    asm!("dc cisw, {}", in(reg) line, options(nostack, preserves_flags))
                },
            }
        }
    }
}

/// Writes back and forgets everything in the caches that all cores share. The
/// thread must stay on its core.
#[doc(alias = "FlushEntireDataCache")]
pub fn flush_shared() {
    let levels = read_register!(clidr_el1) >> 24 & 0b111;
    for level in 2..levels {
        maintain_level(level - 1, Operation::Store);
    }
    for level in (2..=levels).rev() {
        maintain_level(level - 1, Operation::Flush);
    }
    cpu::synchronize_data();
}

/// Writes instructions back to memory, so that this core can run them. The other
/// cores must not have started yet, and the memory must be mapped.
#[doc(alias = "StoreCacheForInit")]
pub fn store_instructions(start: VirtualAddress, size: usize) {
    let end = (start + size).align_up(DATA_CACHE_LINE_SIZE);
    let start = start.align_down(DATA_CACHE_LINE_SIZE);
    // SAFETY: Writing lines back does not change what the program sees. A fault
    // cannot be handled yet and stops the core.
    unsafe { super::user::ams_kern_store_cache(start.get(), end.get()) };
    cpu::synchronize_data_shareable();
    cpu::invalidate_local_instruction_cache();
}

/// Fills a page with zeros.
///
/// # Safety
///
/// `page` must be aligned and valid for writes of a page of normal memory.
#[doc(alias = "ClearPageToZero")]
pub unsafe fn clear_page(page: *mut u8) {
    // One instruction clears as much as one line, as on every Cortex-A57.
    for offset in (0..PAGE_SIZE).step_by(DATA_CACHE_LINE_SIZE) {
        let line = page.wrapping_add(offset);
        // SAFETY: The caller promises that this is part of a page it may write.
        unsafe { asm!("dc zva, {}", in(reg) line, options(nostack, preserves_flags)) };
    }
}
