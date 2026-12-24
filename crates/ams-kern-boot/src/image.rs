// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The parts of a kernel image, and what the loader leaves for the kernel.

use core::ops::Range;

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use bytemuck::{Pod, Zeroable};

use crate::machine::{Machine, WORD_SIZE};
use crate::pages::PageAllocator;

/// Strict device memory, device memory, normal memory and normal memory without
/// caches, in the order of [`MemoryType`](ams_kern_core::page_table::MemoryType).
const MEMORY_TYPES: u64 = 0x44FF_0400;

/// Both halves have 39 bits and pages of 4 KiB. The tables are in cached memory
/// that all cores share.
const TRANSLATION_CONTROL: u64 = 0x11_B519_3519;

const SYSTEM_CONTROL: u64 = 0x34D5_D92D;
/// Memory that can be written is not executable.
const WRITE_EXECUTE_NEVER: u64 = 1 << 19;

/// The registers that a core needs before it can use virtual addresses.
#[doc(alias = "KernelSystemRegisters")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct SystemRegisters {
    pub ttbr0: u64,
    pub ttbr1: u64,
    pub tcr: u64,
    pub mair: u64,
    pub sctlr: u64,
}

const _: () = assert!(size_of::<SystemRegisters>() == 0x28);

impl SystemRegisters {
    pub(crate) const fn new(tables: [PhysicalAddress; 2]) -> Self {
        let [low, high] = tables;
        Self {
            ttbr0: low.get(),
            ttbr1: high.get(),
            tcr: TRANSLATION_CONTROL,
            mair: MEMORY_TYPES,
            sctlr: SYSTEM_CONTROL | WRITE_EXECUTE_NEVER,
        }
    }

    /// Returns the registers for the loader, which writes to its own pages.
    pub(crate) const fn with_writable_code(self) -> Self {
        Self {
            sctlr: self.sctlr & !WRITE_EXECUTE_NEVER,
            ..self
        }
    }

    pub(crate) fn store(&self, machine: &mut impl Machine, address: PhysicalAddress) {
        let words: &[u64] = bytemuck::cast_slice(core::slice::from_ref(self));
        for (index, word) in words.iter().enumerate() {
            machine.write(address + index * WORD_SIZE, *word);
        }
    }
}

/// Where the parts of a kernel are, as offsets from the start of the image.
///
/// The image has the same as 13 numbers of 32 bits, relative to the first one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelLayout {
    pub text: Range<usize>,
    pub rodata: Range<usize>,
    /// The part of the data that the image contains.
    pub data: Range<usize>,
    pub bss: Range<usize>,
    /// Where the memory starts that the kernel shares between its slabs.
    pub resource: usize,
    pub dynamic: usize,
    pub init_array: Range<usize>,
    pub system_registers: usize,
}

impl KernelLayout {
    /// Reads the layout of the kernel at `start`.
    ///
    /// # Panics
    ///
    /// Panics if the parts are not in order or do not have their own pages.
    pub fn load(machine: &impl Machine, address: PhysicalAddress, start: PhysicalAddress) -> Self {
        let offset = |index: usize| {
            let address = address + index * size_of::<u32>();
            let word = machine.read(address.align_down(WORD_SIZE));
            (word >> (address.offset_in(WORD_SIZE) * 8)) as u32
        };
        let base = address - start;
        let at = |index| offset(index).wrapping_add(base as u32) as usize;
        let layout = Self {
            text: at(0)..at(1),
            rodata: at(2)..at(3),
            data: at(4)..at(5),
            bss: at(6)..at(7),
            resource: at(8),
            dynamic: at(9),
            init_array: at(10)..at(11),
            system_registers: at(12),
        };
        layout.check();
        layout
    }

    fn check(&self) {
        let starts_and_ends = [
            self.text.start,
            self.text.end,
            self.rodata.start,
            self.rodata.end,
            self.data.start,
            self.bss.end,
        ];
        assert!(
            starts_and_ends
                .iter()
                .all(|offset| offset.is_multiple_of(PAGE_SIZE)),
            "a part of the kernel does not have its own pages"
        );
        let [.., data, end] = starts_and_ends;
        assert!(
            starts_and_ends.is_sorted()
                && [data, self.data.end, self.bss.start, end, self.resource].is_sorted(),
            "the parts of the kernel are not in order"
        );
    }

    /// Returns all of the image that the kernel keeps in memory.
    pub const fn mapped(&self) -> Range<usize> {
        self.text.start..self.bss.end
    }
}

/// Where the archive with the first processes is.
#[doc(alias = "InitialProcessBinaryLayoutWithSize")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct InitialProcesses {
    pub address: u64,
    /// The start of the kernel.
    pub kernel_address: u64,
    /// This is zero if there is no archive.
    pub size: u64,
}

/// What the loader leaves for the kernel in its own memory.
#[doc(alias = "GetFinalState")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct Handover {
    pub pages: PageAllocator,
    pub initial_processes: InitialProcesses,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Image, START, Simulated};

    #[test]
    fn layouts_are_relative_to_themselves() {
        let image = Image::default();
        let mut machine = Simulated::new(START, 0x10_0000);
        image.store(&mut machine, START);
        let layout = KernelLayout::load(&machine, START + image.layout, START);
        assert_eq!(layout.text, 0..0x3000);
        assert_eq!(layout.rodata, 0x3000..0x5000);
        assert_eq!(layout.data, 0x5000..0x5800);
        assert_eq!(layout.bss, 0x5800..0x8000);
        assert_eq!(layout.mapped(), 0..0x8000);
        assert_eq!(layout.system_registers, image.system_registers);
    }

    #[test]
    #[should_panic(expected = "its own pages")]
    fn parts_share_no_pages() {
        let image = Image {
            rodata_end: 0x4800,
            ..Image::default()
        };
        let mut machine = Simulated::new(START, 0x10_0000);
        image.store(&mut machine, START);
        KernelLayout::load(&machine, START + image.layout, START);
    }

    #[test]
    #[should_panic(expected = "not in order")]
    fn parts_do_not_overlap() {
        let image = Image {
            bss_end: 0x5000,
            ..Image::default()
        };
        let mut machine = Simulated::new(START, 0x10_0000);
        image.store(&mut machine, START);
        KernelLayout::load(&machine, START + image.layout, START);
    }

    #[test]
    fn only_the_loader_executes_memory_that_it_writes() {
        let tables = [
            PhysicalAddress::new(0x8000_1000),
            PhysicalAddress::new(0x8000_2000),
        ];
        let registers = SystemRegisters::new(tables);
        assert_eq!(registers.sctlr, 0x34DD_D92D);
        assert_eq!(registers.with_writable_code().sctlr, 0x34D5_D92D);
        let mut machine = Simulated::new(START, 0x1000);
        registers.store(&mut machine, START + 8);
        assert_eq!(machine.read(START + 8), 0x8000_1000);
        assert_eq!(machine.read(START + 0x20), 0x44FF_0400);
    }
}
