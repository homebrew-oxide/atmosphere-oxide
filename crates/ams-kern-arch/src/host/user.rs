// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory of a simulated process.
//!
//! Tests can map pages with the functions in [`simulated`], which all processes
//! see. Where the page tables of processes are simulated too, they come first.
//! Everything else is a fault.

use std::collections::BTreeMap;
use std::ops::Range;
use std::slice;
use std::sync::atomic::AtomicU8;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ams_kern_core::address::PAGE_SIZE;

use self::simulated::{Access, Page, Table};
use crate::SetOnce;

type Pages = BTreeMap<u64, &'static Page>;

static PAGES: Mutex<Pages> = Mutex::new(Pages::new());
static TABLE: SetOnce<Table> = SetOnce::new();

fn pages() -> MutexGuard<'static, Pages> {
    PAGES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Returns the byte at an address, or `None` for a fault.
fn byte(address: u64, access: Access) -> Option<&'static AtomicU8> {
    let offset = address % PAGE_SIZE as u64;
    let address = address - offset;
    let page = match TABLE.get().and_then(|table| table(address, access)) {
        Some(page) => page,
        None => *pages().get(&address)?,
    };
    Some(&page[offset as usize])
}

pub(super) fn is_writable(address: u64) -> bool {
    byte(address, Access::Write).is_some()
}

/// Copies bytes until `stop` or a fault. Returns the number, or `None` for a
/// fault. What was copied before a fault stays, as on the console.
fn read(from: u64, to: &mut [u8], access: Access, stop: impl Fn(u8) -> bool) -> Option<usize> {
    for (index, to) in to.iter_mut().enumerate() {
        *to = byte(from.checked_add(index as u64)?, access)?.load(Relaxed);
        if stop(*to) {
            return Some(index + 1);
        }
    }
    Some(to.len())
}

fn write(to: u64, from: &[u8]) -> Option<()> {
    for (index, &from) in from.iter().enumerate() {
        byte(to.checked_add(index as u64)?, Access::Write)?.store(from, Relaxed);
    }
    Some(())
}

/// What tests do with the memory of the process.
pub mod simulated {
    use super::*;

    /// The content of a page.
    pub type Page = [AtomicU8; PAGE_SIZE];

    /// Who accesses memory, and why.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Access {
        Read,
        Write,
        /// The kernel reads with its own permissions.
        PrivilegedRead,
    }

    /// Finds the page at an address in the current process. Returns `None` if there
    /// is none, or if its permissions do not allow the access.
    pub type Table = fn(address: u64, access: Access) -> Option<&'static Page>;

    /// # Panics
    ///
    /// Panics if there already is one.
    pub fn set_table(table: Table) {
        TABLE.set(table);
    }

    /// Maps pages with zeros. They are never freed.
    pub fn map(address: u64, num_pages: usize) {
        assert_eq!(address % PAGE_SIZE as u64, 0, "the address is not aligned");
        let addresses = (0..num_pages).map(|page| address + (page * PAGE_SIZE) as u64);
        let new = || &*Box::leak(Box::new([const { AtomicU8::new(0) }; PAGE_SIZE]));
        pages().extend(addresses.map(|address| (address, new())));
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
        read(address, &mut bytes, Access::Read, |_| false).expect("the memory is mapped");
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
unsafe fn read_with(to: *mut u8, from: u64, size: usize, access: Access) -> usize {
    let mut bytes = vec![0; size];
    let result = read(from, &mut bytes, access, |_| false);
    // SAFETY: As the caller promises.
    unsafe { to.copy_from_nonoverlapping(bytes.as_ptr(), size) };
    usize::from(result.is_some())
}

/// # Safety
///
/// `to` must be valid for writes of `size` bytes.
pub unsafe fn read_raw(to: *mut u8, from: u64, size: usize) -> usize {
    // SAFETY: As the caller promises.
    unsafe { read_with(to, from, size, Access::Read) }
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
    read(from, to, Access::Read, |byte| byte == 0).unwrap_or(0)
}

/// # Safety
///
/// `to` must be valid for a write.
pub unsafe fn ams_kern_read_privileged_word(to: *mut u32, from: u64) -> usize {
    // SAFETY: As the caller promises.
    unsafe { read_with(to.cast(), from, 4, Access::PrivilegedRead) }
}

fn update(address: u64, new: impl Fn(u32) -> Option<u32>) -> Option<u32> {
    let mut bytes = [0; 4];
    read(address, &mut bytes, Access::Read, |_| false)?;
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
        let is_read = read(from + offset as u64, bytes, Access::Read, |_| false).is_some();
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
