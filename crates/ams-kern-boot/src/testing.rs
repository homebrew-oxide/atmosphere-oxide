// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory and a small kernel for tests.

use std::boxed::Box;
use std::vec::Vec;

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use ams_kern_core::page_table::{Entry, Level};

use crate::image::SystemRegisters;
use crate::machine::{Machine, WORD_SIZE};

/// Where the memory starts.
pub const START: PhysicalAddress = PhysicalAddress::new(0x8000_0000);

type Page = [u64; PAGE_SIZE / WORD_SIZE];

/// Memory that only has the pages that were written.
pub struct Simulated {
    start: PhysicalAddress,
    pages: Vec<Option<Box<Page>>>,
    seed: u64,
    /// These are set after the memory management unit is on. Then only memory
    /// can be used whose virtual address has the right [distance](Self::distance).
    pub registers: Option<SystemRegisters>,
    /// The distance to the virtual addresses, if they are not the same anymore.
    pub distance: u64,
    /// Ranges whose instructions the processor can see.
    pub instructions: Vec<(PhysicalAddress, usize)>,
}

impl Simulated {
    pub fn new(start: PhysicalAddress, size: usize) -> Self {
        Self::with_seed(start, size, 1)
    }

    pub fn with_seed(start: PhysicalAddress, size: usize, seed: u64) -> Self {
        Self {
            start,
            pages: (0..size / PAGE_SIZE).map(|_| None).collect(),
            seed: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15),
            registers: None,
            distance: 0,
            instructions: Vec::new(),
        }
    }

    /// Returns the index of the page and of the word in it.
    fn index_of(&self, address: PhysicalAddress) -> (usize, usize) {
        assert!(address.is_aligned(WORD_SIZE));
        let page = (address - self.start) / PAGE_SIZE;
        assert!(page < self.pages.len(), "{address:?} is not in the memory");
        (page, address.offset_in(PAGE_SIZE) / WORD_SIZE)
    }

    fn load(&self, address: PhysicalAddress) -> u64 {
        let (page, word) = self.index_of(address);
        self.pages[page].as_ref().map_or(0, |page| page[word])
    }

    /// Checks that the memory management unit can find an address.
    fn check(&self, address: PhysicalAddress, is_write: bool) {
        let Some(registers) = self.registers else {
            return;
        };
        let virtual_address = address.get().wrapping_add(self.distance);
        let is_high = virtual_address >> 63 != 0;
        let root = if is_high {
            registers.ttbr1
        } else {
            registers.ttbr0
        };
        let mut table = PhysicalAddress::new(root);
        let mut level = Level::L1;
        let entry = loop {
            let index = level.index_of(virtual_address);
            let entry = Entry::from_raw(self.load(table + index * WORD_SIZE));
            match level.child() {
                Some(child) if entry.is_mapped_table() => {
                    table = entry.table_address();
                    level = child;
                }
                _ => break entry,
            }
        };
        assert!(entry.is_mapped(), "{address:?} is not mapped");
        assert_eq!(
            entry.block_address(level),
            address.align_down(level.block_size())
        );
        assert!(!is_write || !entry.attributes().is_read_only());
    }
}

impl Machine for Simulated {
    fn read(&self, address: PhysicalAddress) -> u64 {
        self.check(address, false);
        self.load(address)
    }

    fn write(&mut self, address: PhysicalAddress, value: u64) {
        self.check(address, true);
        let (page, word) = self.index_of(address);
        let page = self.pages[page].get_or_insert_with(|| Box::new([0; PAGE_SIZE / WORD_SIZE]));
        page[word] = value;
    }

    fn synchronize(&mut self) {}

    fn invalidate_tlb(&mut self) {}

    fn store_instructions(&mut self, start: PhysicalAddress, size: usize) {
        self.instructions.push((start, size));
    }

    fn enable_translation(&mut self, registers: &SystemRegisters) {
        assert!(self.registers.is_none());
        self.registers = Some(*registers);
    }

    fn random(&mut self) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        self.seed
    }
}

/// A kernel image. The fields are offsets in it.
#[derive(Clone)]
pub struct Image {
    pub rodata: usize,
    pub rodata_end: usize,
    pub data_end: usize,
    pub bss_end: usize,
    pub layout: usize,
    pub system_registers: usize,
    pub dynamic: usize,
    pub init_array_size: usize,
    /// Words in the data that need the address of the kernel.
    pub relocations: Vec<usize>,
}

impl Default for Image {
    fn default() -> Self {
        Self {
            rodata: 0x3000,
            rodata_end: 0x5000,
            data_end: 0x5800,
            bss_end: 0x8000,
            layout: 0x3014,
            system_registers: 0x3100,
            dynamic: 0x4000,
            init_array_size: 0,
            relocations: [0x4800, 0x5000, 0x57F8].to_vec(),
        }
    }
}

impl Image {
    /// Returns what is at an offset before the relocations are applied.
    pub fn word(&self, offset: usize) -> u64 {
        const RELA_SIZE: usize = 3 * WORD_SIZE;
        let dynamic = [
            7,
            self.data_end as u64,
            8,
            (self.relocations.len() * RELA_SIZE) as u64,
            9,
            RELA_SIZE as u64,
            0,
            0,
        ];
        let layout = [
            0,
            self.rodata,
            self.rodata,
            self.rodata_end,
            self.rodata_end,
            self.data_end,
            self.data_end,
            self.bss_end,
            self.bss_end,
            self.dynamic,
            self.dynamic,
            self.dynamic + self.init_array_size,
            self.system_registers,
        ];
        let half = |offset: usize| {
            let index = offset.checked_sub(self.layout).map(|offset| offset / 4);
            let field = index.and_then(|index| layout.get(index));
            field.map(|field| (*field as u32).wrapping_sub(self.layout as u32))
        };
        if let (low, high @ Some(_)) | (low @ Some(_), high) = (half(offset), half(offset + 4)) {
            return u64::from(low.unwrap_or(0)) | u64::from(high.unwrap_or(0)) << 32;
        }
        if let Some(index) = offset.checked_sub(self.dynamic)
            && let Some(word) = dynamic.get(index / WORD_SIZE)
        {
            return *word;
        }
        if let Some(index) = offset.checked_sub(self.data_end)
            && let Some(target) = self.relocations.get(index / RELA_SIZE)
        {
            let entry = [*target as u64, 0x403, addend(*target)];
            return entry[index % RELA_SIZE / WORD_SIZE];
        }
        if offset < self.data_end {
            0xA5A5_0000_0000_0000 | offset as u64
        } else {
            0
        }
    }

    /// Writes the image to memory, with the relocations in its last part.
    pub fn store(&self, machine: &mut Simulated, start: PhysicalAddress) {
        for offset in (0..self.bss_end).step_by(WORD_SIZE) {
            machine.write(start + offset, self.word(offset));
        }
    }
}

/// Returns what a relocation adds to the address of the kernel.
pub fn addend(target: usize) -> u64 {
    target as u64 / 2
}
