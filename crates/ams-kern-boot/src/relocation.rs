// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Adjusts the addresses in a program to where it runs.

use ams_kern_core::address::PhysicalAddress;

use crate::machine::{Machine, WORD_SIZE};

/// The only type that a program without imports has.
#[doc(alias = "R_AARCH64_RELATIVE")]
const RELATIVE: u64 = 0x403;

/// Sizes and offsets from the dynamic section.
#[derive(Default)]
struct Tables {
    rel: Table,
    rela: Table,
    relr: Table,
}

#[derive(Default)]
struct Table {
    offset: u64,
    size: u64,
    entry_size: u64,
}

impl Table {
    /// Returns where the entries are.
    fn entries(&self, base: u64, words: u64) -> impl Iterator<Item = u64> + use<> {
        let entry_size = words * WORD_SIZE as u64;
        assert!(
            self.size == 0 || self.entry_size == entry_size,
            "the relocations have an unknown format"
        );
        let start = base.wrapping_add(self.offset);
        (0..self.size / entry_size).map(move |index| start + index * entry_size)
    }
}

/// A program in memory whose pages can be in another order.
struct Program<'a, M, T> {
    machine: &'a mut M,
    translate: T,
    base: u64,
}

impl<M: Machine, T: Fn(&M, u64) -> PhysicalAddress> Program<'_, M, T> {
    fn read(&self, address: u64) -> u64 {
        self.machine.read((self.translate)(self.machine, address))
    }

    fn write(&mut self, address: u64, value: u64) {
        let address = (self.translate)(self.machine, address);
        self.machine.write(address, value);
    }

    fn add_base(&mut self, address: u64) {
        let value = self.read(address).wrapping_add(self.base);
        self.write(address, value);
    }

    fn tables(&self, mut dynamic: u64) -> Tables {
        let mut tables = Tables::default();
        loop {
            let value = self.read(dynamic + WORD_SIZE as u64);
            match self.read(dynamic) {
                0 => return tables,
                7 => tables.rela.offset = value,
                8 => tables.rela.size = value,
                9 => tables.rela.entry_size = value,
                17 => tables.rel.offset = value,
                18 => tables.rel.size = value,
                19 => tables.rel.entry_size = value,
                35 => tables.relr.size = value,
                36 => tables.relr.offset = value,
                37 => tables.relr.entry_size = value,
                _ => {}
            }
            dynamic += 2 * WORD_SIZE as u64;
        }
    }

    /// Returns the address that an entry of a table is about.
    fn target(&self, entry: u64) -> u64 {
        let info = self.read(entry + WORD_SIZE as u64);
        assert_eq!(info, RELATIVE, "the program has imports");
        self.base.wrapping_add(self.read(entry))
    }

    fn relocate(&mut self, dynamic: u64) {
        let tables = self.tables(dynamic);
        for entry in tables.rel.entries(self.base, 2) {
            self.add_base(self.target(entry));
        }
        for entry in tables.rela.entries(self.base, 3) {
            let addend = self.read(entry + 2 * WORD_SIZE as u64);
            self.write(self.target(entry), self.base.wrapping_add(addend));
        }
        // An even entry is an address, and an odd one says which of the 63 words
        // after the last ones need the same.
        let mut next = 0;
        for entry in tables.relr.entries(self.base, 1) {
            let entry = self.read(entry);
            if entry & 1 == 0 {
                next = self.base.wrapping_add(entry);
                self.add_base(next);
                next += WORD_SIZE as u64;
            } else {
                for bit in (1..u64::BITS).filter(|bit| entry >> bit & 1 != 0) {
                    self.add_base(next + (bit as usize - 1) as u64 * WORD_SIZE as u64);
                }
                next += 63 * WORD_SIZE as u64;
            }
        }
    }
}

/// Applies the relocations of a program that runs at `base` and has its dynamic
/// section at `dynamic`. `translate` returns where an address is in memory.
#[doc(alias = "ApplyRelocations")]
pub fn relocate<M: Machine>(
    machine: &mut M,
    base: u64,
    dynamic: u64,
    translate: impl Fn(&M, u64) -> PhysicalAddress,
) {
    let mut program = Program {
        machine,
        translate,
        base,
    };
    program.relocate(dynamic);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{START, Simulated};

    /// Where the program thinks it is.
    const BASE: u64 = 0xFFFF_FFC0_1234_5000;
    const DATA: usize = 0x400;

    /// Creates a program with these tags, and with numbers in its data.
    fn program(words: &[(usize, &[u64])]) -> Simulated {
        let mut machine = Simulated::new(START, 0x1000);
        for index in 0..0x80 {
            machine.write(START + DATA + index * WORD_SIZE, index as u64);
        }
        for (offset, words) in words {
            for (index, word) in words.iter().enumerate() {
                machine.write(START + *offset + index * WORD_SIZE, *word);
            }
        }
        machine
    }

    fn apply(machine: &mut Simulated) {
        relocate(machine, BASE, BASE, |_, address| {
            START + (address - BASE) as usize
        });
    }

    fn data(machine: &Simulated, index: usize) -> u64 {
        machine.read(START + DATA + index * WORD_SIZE)
    }

    #[test]
    fn all_formats_add_the_base() {
        let data_offset = DATA as u64;
        let mut machine = program(&[
            (
                0,
                &[
                    7, 0x100, 8, 48, 9, 24, 17, 0x200, 18, 16, 19, 16, 5, 1, 36, 0x300, 35, 24, 37,
                    8, 0, 0, 7, 0xBAD,
                ],
            ),
            (
                0x100,
                &[data_offset, 0x403, 0x1234, data_offset + 8, 0x403, 0x5678],
            ),
            (0x200, &[data_offset + 16, 0x403]),
            (0x300, &[data_offset + 24, 0b1011, 0b11]),
        ]);
        apply(&mut machine);
        assert_eq!(data(&machine, 0), BASE + 0x1234);
        assert_eq!(data(&machine, 1), BASE + 0x5678);
        let changed: std::vec::Vec<_> = (2..0x80)
            .filter(|index| data(&machine, *index) != *index as u64)
            .collect();
        // Bits 1 and 3 are the first and the third word after the address.
        assert_eq!(changed, [2, 3, 4, 6, 67]);
        for index in changed {
            assert_eq!(data(&machine, index), BASE + index as u64);
        }
    }

    #[test]
    fn programs_without_tables_stay_as_they_are() {
        let mut machine = program(&[(0, &[0, 0])]);
        apply(&mut machine);
        assert!((0..0x80).all(|index| data(&machine, index) == index as u64));
    }

    #[test]
    #[should_panic(expected = "imports")]
    fn imports_are_not_possible() {
        let mut machine = program(&[
            (0, &[7, 0x100, 8, 24, 9, 24, 0, 0]),
            (0x100, &[DATA as u64, 0x401, 0]),
        ]);
        apply(&mut machine);
    }

    #[test]
    #[should_panic(expected = "unknown format")]
    fn entries_have_a_fixed_size() {
        let mut machine = program(&[(0, &[7, 0x100, 8, 24, 9, 16, 0, 0])]);
        apply(&mut machine);
    }
}
