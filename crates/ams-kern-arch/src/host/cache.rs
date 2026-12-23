// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Caches that need no maintenance.

use ams_kern_core::address::{PAGE_SIZE, VirtualAddress};

/// Does nothing here.
pub fn flush_shared() {}

/// Does nothing here.
pub fn store_instructions(_start: VirtualAddress, _size: usize) {}

/// Fills a page with zeros.
///
/// # Safety
///
/// `page` must be aligned and valid for writes of a page.
pub unsafe fn clear_page(page: *mut u8) {
    // SAFETY: As the caller promises.
    unsafe { page.write_bytes(0, PAGE_SIZE) };
}
