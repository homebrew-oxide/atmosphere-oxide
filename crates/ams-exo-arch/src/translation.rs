// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What to do after a change of the page tables.

use core::arch::asm;

use crate::core::{synchronize_instructions, synchronize_shared_data};

/// Makes all cores read the page tables again.
#[doc(alias = "EnsureMappingConsistency")]
pub fn synchronize() {
    synchronize_shared_data();
    // SAFETY: The cores get the same translations again from the page tables.
    unsafe { asm!("tlbi alle3is", options(nostack, preserves_flags)) };
    synchronize_shared_data();
    synchronize_instructions();
}

/// Makes all cores read the entry of one page again.
#[doc(alias = "EnsureMappingConsistency")]
pub fn synchronize_page(address: u64) {
    synchronize_shared_data();
    let page = address >> 12;
    // SAFETY: As for `synchronize`.
    unsafe { asm!("tlbi vae3is, {}", in(reg) page, options(nostack, preserves_flags)) };
    synchronize_shared_data();
    synchronize_instructions();
}
