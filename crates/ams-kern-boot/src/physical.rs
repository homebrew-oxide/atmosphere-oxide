// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory and the processor of the console.

use core::arch::asm;

use ams_kern_arch::{cache, cpu, monitor};
use ams_kern_core::address::{PhysicalAddress, VirtualAddress};

use crate::image::SystemRegisters;
use crate::machine::Machine;

/// Memory that is mapped at a fixed distance from where it is.
///
/// This takes no locks, because they do not work before the caches are on.
#[derive(Debug)]
pub struct PhysicalMemory {
    /// What to add to a physical address to get a virtual one.
    distance: u64,
}

impl PhysicalMemory {
    /// # Safety
    ///
    /// All memory that is used through this must be at that distance and must not
    /// be used by anything else. With tables that are used through it, the running
    /// program must stay mapped. Only one core can run.
    pub const unsafe fn new(distance: u64) -> Self {
        Self { distance }
    }

    fn pointer(&self, address: PhysicalAddress) -> *mut u64 {
        core::ptr::with_exposed_provenance_mut(address.get().wrapping_add(self.distance) as usize)
    }
}

impl Machine for PhysicalMemory {
    fn read(&self, address: PhysicalAddress) -> u64 {
        // SAFETY: `new` has the promise that this is mapped memory. The accesses are
        // volatile because the MMU also reads the tables.
        unsafe { self.pointer(address).read_volatile() }
    }

    fn write(&mut self, address: PhysicalAddress, value: u64) {
        // SAFETY: As above, and nothing else uses it.
        unsafe { self.pointer(address).write_volatile(value) };
    }

    fn synchronize(&mut self) {
        cpu::synchronize_data_shareable();
    }

    fn invalidate_tlb(&mut self) {
        cpu::synchronize_data_shareable();
        cpu::invalidate_tlb();
    }

    fn store_instructions(&mut self, start: PhysicalAddress, size: usize) {
        let start = VirtualAddress::new(start.get().wrapping_add(self.distance));
        cache::store_instructions(start, size);
    }

    fn enable_translation(&mut self, registers: &SystemRegisters) {
        // SAFETY: The running program is mapped where it is, as `new` has the
        // promise.
        unsafe {
            asm!(
                "msr ttbr0_el1, {ttbr0}",
                "msr ttbr1_el1, {ttbr1}",
                "msr mair_el1, {mair}",
                "msr tcr_el1, {tcr}",
                "dsb ish",
                "isb",
                "msr sctlr_el1, {sctlr}",
                "isb",
                ttbr0 = in(reg) registers.ttbr0,
                ttbr1 = in(reg) registers.ttbr1,
                mair = in(reg) registers.mair,
                tcr = in(reg) registers.tcr,
                sctlr = in(reg) registers.sctlr,
                options(nostack, preserves_flags),
            );
        }
    }

    fn random(&mut self) -> u64 {
        const GENERATE_RANDOM_BYTES: u64 = 0xC300_0005;
        let mut registers = [
            GENERATE_RANDOM_BYTES,
            size_of::<u64>() as u64,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        // SAFETY: This only returns registers. Interrupts are off until the first
        // thread runs.
        unsafe { monitor::call::<1>(&mut registers) };
        let [status, number, ..] = registers;
        assert_eq!(status, 0, "the monitor has no random numbers");
        number
    }
}
