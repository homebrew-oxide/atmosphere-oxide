// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Maintenance of the caches by threads.
//!
//! A thread can lose its core in the middle of this. The interrupt handler makes
//! sure that the work is complete before another core continues it.
//!
//! None of the functions can be used on the main threads before
//! [`crate::sched::enter_kernel`].

use ams_kern_arch::cache::{self, LINE_SIZE};
use ams_kern_arch::cpu;
use ams_kern_arch::exception::ThreadFlags;
use ams_kern_arch::user::{Access, Fault};
use ams_kern_core::address::{ProcessAddress, VirtualAddress};
use ams_kern_core::cpu::CoreMask;

use crate::interrupt;
use crate::thread::FlagGuard;

pub use ams_kern_arch::cache::{clear_page, store_instructions};

/// The end of the addresses that can belong to a process.
const PROCESS_END: u64 = 1 << 48;

/// Returns the lines that contain a part of a range, as an address and a size.
fn lines(start: u64, size: usize) -> Access<(u64, usize)> {
    let end = start.checked_add(size as u64).ok_or(Fault)?;
    let end = end
        .checked_next_multiple_of(LINE_SIZE as u64)
        .ok_or(Fault)?;
    let start = start - start % LINE_SIZE as u64;
    Ok((start, (end - start) as usize))
}

fn process_range(start: ProcessAddress, size: usize) -> Access<u64> {
    let start = start.get();
    match start.checked_add(size as u64) {
        Some(end) if end <= PROCESS_END => Ok(start),
        _ => Err(Fault),
    }
}

fn store_range(start: u64, size: usize) -> Access<()> {
    let _flag = FlagGuard::new(ThreadFlags::IN_CACHE_MAINTENANCE);
    let (start, size) = lines(start, size)?;
    cache::store_lines(start, size)?;
    cpu::synchronize_data();
    Ok(())
}

fn flush_range(start: u64, size: usize) -> Access<()> {
    let _flag = FlagGuard::new(ThreadFlags::IN_CACHE_MAINTENANCE);
    let (start, size) = lines(start, size)?;
    cache::flush_lines(start, size)?;
    cpu::synchronize_data();
    Ok(())
}

/// Forgets a range. The lines that are only partly in it are flushed, so that
/// nothing next to it is lost.
///
/// # Safety
///
/// No value in the range may be in use.
unsafe fn invalidate_range(start: u64, size: usize) -> Access<()> {
    let _flag = FlagGuard::new(ThreadFlags::IN_CACHE_MAINTENANCE);
    let (mut first, mut rest) = lines(start, size)?;
    let end = start + size as u64;
    if first != start {
        cache::flush_lines(first, LINE_SIZE)?;
        first += LINE_SIZE as u64;
        rest -= LINE_SIZE;
    }
    if rest != 0 && !end.is_multiple_of(LINE_SIZE as u64) {
        rest -= LINE_SIZE;
        cache::flush_lines(first + rest as u64, LINE_SIZE)?;
    }
    cpu::synchronize_data();
    // SAFETY: These lines only have bytes of the range.
    unsafe { cache::invalidate_lines(first, rest) }?;
    cpu::synchronize_data();
    Ok(())
}

/// Writes memory of the kernel back, so that devices see it.
///
/// # Panics
///
/// Panics if the memory is not mapped.
#[doc(alias = "StoreDataCache")]
pub fn store(start: VirtualAddress, size: usize) {
    store_range(start.get(), size).expect("the memory of the kernel is mapped");
}

/// Writes memory of the kernel back and forgets it.
///
/// # Panics
///
/// Panics if the memory is not mapped.
#[doc(alias = "FlushDataCache")]
pub fn flush(start: VirtualAddress, size: usize) {
    flush_range(start.get(), size).expect("the memory of the kernel is mapped");
}

/// Forgets memory, so that the kernel sees what a device has written.
///
/// # Safety
///
/// No value of the kernel in this memory may be in use, because writes to it can
/// be lost.
///
/// # Panics
///
/// Panics if the memory is not mapped.
#[doc(alias = "InvalidateDataCache")]
pub unsafe fn invalidate(start: VirtualAddress, size: usize) {
    // SAFETY: As the caller promises.
    unsafe { invalidate_range(start.get(), size) }.expect("the memory of the kernel is mapped");
}

/// Writes memory of the current process back.
#[doc(alias = "StoreDataCache")]
pub fn store_process(start: ProcessAddress, size: usize) -> Access<()> {
    store_range(process_range(start, size)?, size)
}

/// Writes memory of the current process back and forgets it.
#[doc(alias = "FlushDataCache")]
pub fn flush_process(start: ProcessAddress, size: usize) -> Access<()> {
    flush_range(process_range(start, size)?, size)
}

/// Forgets memory of the current process.
#[doc(alias = "InvalidateDataCache")]
pub fn invalidate_process(start: ProcessAddress, size: usize) -> Access<()> {
    let start = process_range(start, size)?;
    // SAFETY: The process can change this memory at any time, so the kernel has
    // no values there that matter to itself.
    unsafe { invalidate_range(start, size) }
}

/// Writes everything back and forgets it.
#[doc(alias = "FlushEntireDataCache")]
pub fn flush_all() {
    crate::sched::lock().disable_core_migration();
    cache::flush_shared();
    crate::sched::lock().enable_core_migration();
}

/// Makes every core read instructions from memory again.
#[doc(alias = "InvalidateEntireInstructionCache")]
pub fn invalidate_instructions() {
    cpu::invalidate_instruction_caches();
    // The other cores can still have old instructions in their pipelines. If this
    // thread changes its core, the old one drops them with the switch.
    interrupt::synchronize_cores(CoreMask::ALL);
}
