// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A simulated core. There is only one, and nothing interrupts it.

use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr;

use ams_kern_core::address::{PhysicalAddress, ProcessAddress, VirtualAddress};
use ams_kern_core::cpu::CoreId;

use super::context::ThreadContext;
use super::user;

pub const DATA_CACHE_LINE_SIZE: usize = 0x40;
pub const INSTRUCTION_CACHE_LINE_SIZE: usize = 0x40;

thread_local! {
    static CURRENT: Cell<*const ThreadContext> = const { Cell::new(ptr::null()) };
    static ARE_INTERRUPTS_ENABLED: Cell<bool> = const { Cell::new(true) };
}

pub fn current_core() -> CoreId {
    CoreId::FIRST
}

/// Returns the context of the running thread, or null if this thread of the host
/// is not part of the simulation.
pub fn thread_pointer() -> *const ThreadContext {
    CURRENT.get()
}

/// Makes this thread of the host the one that runs the simulation.
///
/// # Safety
///
/// `context` must stay valid until the next call.
pub unsafe fn set_thread_pointer(context: *const ThreadContext) {
    CURRENT.set(context);
}

pub fn is_panicking() -> bool {
    std::thread::panicking()
}

/// Keeps interrupts away from the current core.
#[derive(Debug)]
#[must_use = "interrupts are enabled again when this is dropped"]
pub struct InterruptGuard {
    old: bool,
    not_send: PhantomData<*const ()>,
}

pub fn disable_interrupts() -> InterruptGuard {
    InterruptGuard {
        old: ARE_INTERRUPTS_ENABLED.replace(false),
        not_send: PhantomData,
    }
}

pub fn are_interrupts_enabled() -> bool {
    ARE_INTERRUPTS_ENABLED.get()
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        ARE_INTERRUPTS_ENABLED.set(self.old);
    }
}

/// # Safety
///
/// As on the console.
pub unsafe fn enable_interrupts() {
    ARE_INTERRUPTS_ENABLED.set(true);
}

/// Returns to the thread that runs the simulation.
///
/// # Safety
///
/// As on the console.
pub unsafe fn idle(idle: *const ThreadContext) -> Option<*const ThreadContext> {
    Some(idle)
}

macro_rules! no_effect {
    ($($name:ident)+) => {$(
        /// Does nothing here.
        pub fn $name() {}
    )+};
}

no_effect! {
    synchronize_data
    synchronize_data_shareable
    synchronize_writes_shareable
    order_data
    synchronize_instructions
    synchronize_data_and_instructions
    synchronize_data_and_instructions_system
    invalidate_local_instruction_cache
    invalidate_instruction_caches
    invalidate_tlb
    invalidate_tlb_for_data
}

/// Returns the same number.
pub fn physical_address(address: VirtualAddress) -> Option<PhysicalAddress> {
    Some(PhysicalAddress::new(address.get()))
}

/// Returns true if the simulated process can write to an address.
pub fn can_process_update(address: ProcessAddress) -> bool {
    user::is_writable(address.get())
}

/// Returns zeros, because this core has no such registers.
pub fn implementation_controls() -> (u64, u64) {
    (0, 0)
}

/// Does nothing here.
pub fn invalidate_tlb_of_address_space(_asid: u16) {}

/// Does nothing here.
pub fn invalidate_tlb_of_page(_address: ProcessAddress) {}

/// Does nothing here.
///
/// # Safety
///
/// This is always safe here.
pub unsafe fn switch_address_space(_ttbr: u64, _process_id: u32) {}

/// Does nothing here.
pub fn set_thread_local_region(_address: ProcessAddress) {}
