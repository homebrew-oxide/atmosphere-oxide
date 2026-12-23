// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Maintenance of the data caches.
//!
//! The functions for a range work with addresses of the kernel and of the current
//! process. An address that is not mapped is a [`Fault`]. They do not wait for
//! the end of the maintenance and do not keep the thread on its core. The rest of
//! the kernel has functions for this that do.

use crate::imp::user as imp;
use crate::user::{Access, Fault};

pub use crate::imp::cache::{clear_page, flush_shared, store_instructions};

pub const LINE_SIZE: usize = crate::cpu::DATA_CACHE_LINE_SIZE;

/// Applies an operation to whole lines.
fn maintain(
    start: u64,
    size: usize,
    operation: unsafe extern "C" fn(u64, u64) -> usize,
) -> Access<()> {
    debug_assert!(start.is_multiple_of(LINE_SIZE as u64) && size.is_multiple_of(LINE_SIZE));
    let end = start.checked_add(size as u64).ok_or(Fault)?;
    // SAFETY: Each function below says why it can use the operation.
    if unsafe { operation(start, end) } == 0 {
        return Err(Fault);
    }
    Ok(())
}

/// Writes lines back to memory. The address and the size must be multiples of
/// [`LINE_SIZE`], here and below.
#[doc(alias = "StoreDataCacheRange")]
pub fn store_lines(start: u64, size: usize) -> Access<()> {
    // This never changes what a program sees.
    maintain(start, size, imp::ams_kern_store_cache)
}

/// Writes lines back to memory and forgets them.
#[doc(alias = "FlushDataCacheRange")]
pub fn flush_lines(start: u64, size: usize) -> Access<()> {
    // As above.
    maintain(start, size, imp::ams_kern_flush_cache)
}

/// Forgets lines, so that the next access sees what a device has written.
///
/// # Safety
///
/// Writes to these lines can be lost. So no value there may be in use.
#[doc(alias = "InvalidateDataCacheRange")]
pub unsafe fn invalidate_lines(start: u64, size: usize) -> Access<()> {
    maintain(start, size, imp::ams_kern_invalidate_cache)
}
