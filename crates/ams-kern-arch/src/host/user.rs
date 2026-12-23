// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory of a simulated process.
//!
//! There is one address space. Tests map pages and look at them with the
//! functions in [`simulated`]. Everything else is a fault.

use std::collections::BTreeMap;
use std::ops::Range;
use std::slice;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ams_kern_core::address::PAGE_SIZE;

type Pages = BTreeMap<u64, Box<[u8; PAGE_SIZE]>>;

static PAGES: Mutex<Pages> = Mutex::new(Pages::new());

fn pages() -> MutexGuard<'static, Pages> {
    PAGES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn split(address: u64) -> (u64, usize) {
    let offset = address % PAGE_SIZE as u64;
    (address - offset, offset as usize)
}

/// Copies bytes until `stop` or a fault. Returns the number, or `None` for a
/// fault. What was copied before a fault stays, as on the console.
fn read(from: u64, to: &mut [u8], stop: impl Fn(u8) -> bool) -> Option<usize> {
    let pages = pages();
    for (index, byte) in to.iter_mut().enumerate() {
        let (page, offset) = split(from.checked_add(index as u64)?);
        *byte = pages.get(&page)?[offset];
        if stop(*byte) {
            return Some(index + 1);
        }
    }
    Some(to.len())
}

fn write(to: u64, from: &[u8]) -> Option<()> {
    let mut pages = pages();
    for (index, &byte) in from.iter().enumerate() {
        let (page, offset) = split(to.checked_add(index as u64)?);
        pages.get_mut(&page)?[offset] = byte;
    }
    Some(())
}

/// What tests do with the memory of the process.
pub mod simulated {
    use super::*;

    /// Maps pages with zeros.
    pub fn map(address: u64, num_pages: usize) {
        let addresses = (0..num_pages).map(|page| address + (page * PAGE_SIZE) as u64);
        pages().extend(addresses.map(|address| {
            assert_eq!(split(address).1, 0, "the address is not aligned");
            (address, Box::new([0; PAGE_SIZE]))
        }));
    }

    pub fn unmap(address: u64, num_pages: usize) {
        let end = address + (num_pages * PAGE_SIZE) as u64;
        pages().retain(|page, _| !(address..end).contains(page));
    }

    /// # Panics
    ///
    /// Panics if the memory is not mapped.
    pub fn load(address: u64, size: usize) -> Vec<u8> {
        let mut bytes = vec![0; size];
        read(address, &mut bytes, |_| false).expect("the memory is mapped");
        bytes
    }

    /// # Panics
    ///
    /// Panics if the memory is not mapped.
    pub fn store(address: u64, bytes: &[u8]) {
        write(address, bytes).expect("the memory is mapped");
    }
}

/// # Safety
///
/// `to` must be valid for writes of `size` bytes.
pub unsafe fn read_raw(to: *mut u8, from: u64, size: usize) -> usize {
    let mut bytes = vec![0; size];
    let result = read(from, &mut bytes, |_| false);
    // SAFETY: As the caller promises.
    unsafe { to.copy_from_nonoverlapping(bytes.as_ptr(), size) };
    usize::from(result.is_some())
}

/// # Safety
///
/// `from` must be valid for reads of `size` bytes.
pub unsafe fn write_raw(to: u64, from: *const u8, size: usize) -> usize {
    // SAFETY: As the caller promises.
    let from = unsafe { slice::from_raw_parts(from, size) };
    usize::from(write(to, from).is_some())
}

pub use read_raw as ams_kern_read_user_bytes;
pub use read_raw as ams_kern_read_user_words;
pub use read_raw as ams_kern_read_user_doublewords;
pub use write_raw as ams_kern_write_user_bytes;
pub use write_raw as ams_kern_write_user_words;
pub use write_raw as ams_kern_write_user_doublewords;

/// # Safety
///
/// `to` must be valid for writes of `size` bytes.
pub unsafe fn ams_kern_read_user_string(to: *mut u8, from: u64, size: usize) -> usize {
    // SAFETY: As the caller promises. The bytes are initialized, because only
    // slices get here.
    let to = unsafe { slice::from_raw_parts_mut(to, size) };
    read(from, to, |byte| byte == 0).unwrap_or(0)
}

/// # Safety
///
/// `to` must be valid for a write.
pub unsafe fn ams_kern_read_privileged_word(to: *mut u32, from: u64) -> usize {
    // SAFETY: As the caller promises.
    unsafe { read_raw(to.cast(), from, 4) }
}

fn update(address: u64, new: impl Fn(u32) -> Option<u32>) -> Option<u32> {
    let mut bytes = [0; 4];
    read(address, &mut bytes, |_| false)?;
    let old = u32::from_ne_bytes(bytes);
    if let Some(new) = new(old) {
        write(address, &new.to_ne_bytes())?;
    }
    Some(old)
}

/// # Safety
///
/// `to` must be valid for a write.
unsafe fn store_old(to: *mut u32, old: Option<u32>) -> usize {
    if let Some(old) = old {
        // SAFETY: As the caller promises.
        unsafe { to.write(old) };
    }
    usize::from(old.is_some())
}

/// # Safety
///
/// `old` must be valid for a write.
pub unsafe fn ams_kern_update_lock(old: *mut u32, address: u64, if_zero: u32, mask: u32) -> usize {
    let result = update(address, |value| {
        Some(if value == 0 { if_zero } else { value | mask })
    });
    // SAFETY: As the caller promises.
    unsafe { store_old(old, result) }
}

/// # Safety
///
/// `old` must be valid for a write.
pub unsafe fn ams_kern_update_if_equal(
    old: *mut i32,
    address: u64,
    expected: i32,
    new: i32,
) -> usize {
    let result = update(address, |value| {
        (value as i32 == expected).then_some(new as u32)
    });
    // SAFETY: As the caller promises.
    unsafe { store_old(old.cast(), result) }
}

/// # Safety
///
/// `old` must be valid for a write.
pub unsafe fn ams_kern_decrement_if_less(old: *mut i32, address: u64, limit: i32) -> usize {
    let result = update(address, |value| {
        ((value as i32) < limit).then_some(value.wrapping_sub(1))
    });
    // SAFETY: As the caller promises.
    unsafe { store_old(old.cast(), result) }
}

/// Does nothing here.
///
/// # Safety
///
/// This is always safe here.
pub unsafe extern "C" fn maintain_cache(_start: u64, _end: u64) -> usize {
    1
}

pub use maintain_cache as ams_kern_store_cache;
pub use maintain_cache as ams_kern_flush_cache;
pub use maintain_cache as ams_kern_invalidate_cache;

fn copy_io(to: u64, from: u64, size: usize, width: usize, is_from_device: bool) -> usize {
    for offset in (0..size).step_by(width) {
        let mut bytes = [0xFF; 4];
        let bytes = &mut bytes[..width];
        let is_read = read(from + offset as u64, bytes, |_| false).is_some();
        if is_from_device && !is_read {
            bytes.fill(0xFF);
        } else if !is_read {
            return 0;
        }
        let is_written = write(to + offset as u64, bytes).is_some();
        if is_from_device && !is_written {
            return 0;
        }
    }
    1
}

macro_rules! io {
    ($($read:ident $write:ident $width:literal)+) => {$(
        /// # Safety
        ///
        /// This is always safe here.
        pub unsafe fn $read(to: u64, from: u64, size: usize) -> usize {
            copy_io(to, from, size, $width, true)
        }

        /// # Safety
        ///
        /// This is always safe here.
        pub unsafe fn $write(to: u64, from: u64, size: usize) -> usize {
            copy_io(to, from, size, $width, false)
        }
    )+};
}

io! {
    ams_kern_read_io_word ams_kern_write_io_word 4
    ams_kern_read_io_halfword ams_kern_write_io_halfword 2
    ams_kern_read_io_byte ams_kern_write_io_byte 1
}

/// There are no such instructions here.
pub fn fault_range() -> Range<usize> {
    0..0
}
