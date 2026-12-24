// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The hardware, as far as the start of the kernel needs it.

use ams_kern_core::address::PhysicalAddress;

use crate::image::SystemRegisters;

pub(crate) const WORD_SIZE: usize = size_of::<u64>();

/// Memory by physical address, and the parts of the processor that work with it.
///
/// Only one core runs. All addresses of words are aligned.
pub trait Machine {
    fn read(&self, address: PhysicalAddress) -> u64;

    fn write(&mut self, address: PhysicalAddress, value: u64);

    /// Waits until the memory management unit can see all writes.
    fn synchronize(&mut self);

    /// Waits like [`Machine::synchronize`] and forgets all translations.
    fn invalidate_tlb(&mut self);

    /// Makes the code that is in a range of memory visible to the processor.
    fn store_instructions(&mut self, start: PhysicalAddress, size: usize);

    /// Turns on the memory management unit and the caches.
    fn enable_translation(&mut self, registers: &SystemRegisters);

    /// Returns a random number that nobody can guess.
    fn random(&mut self) -> u64;
}

/// Returns a random number from `first` to `last`.
#[doc(alias = "GenerateRandomRange")]
#[doc(alias = "GenerateUniformRange")]
pub fn random_between(machine: &mut impl Machine, first: u64, last: u64) -> u64 {
    let Some(count) = (last - first).checked_add(1) else {
        return machine.random();
    };
    // Without the end of the range, every remainder is equally likely.
    let limit = u64::MAX / count * count;
    loop {
        let number = machine.random();
        if number < limit {
            return first + number % count;
        }
    }
}

/// Copies whole words between ranges that can overlap.
pub(crate) fn copy(
    machine: &mut impl Machine,
    to: PhysicalAddress,
    from: PhysicalAddress,
    size: usize,
) {
    let mut copy_word = |offset| {
        let word = machine.read(from + offset);
        machine.write(to + offset, word);
    };
    if to <= from {
        (0..size).step_by(WORD_SIZE).for_each(&mut copy_word);
    } else {
        (0..size).step_by(WORD_SIZE).rev().for_each(&mut copy_word);
    }
}

pub(crate) fn clear(machine: &mut impl Machine, start: PhysicalAddress, size: usize) {
    for offset in (0..size).step_by(WORD_SIZE) {
        machine.write(start + offset, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Simulated;

    const START: PhysicalAddress = PhysicalAddress::new(0x8000_0000);

    #[test]
    fn random_numbers_reach_both_ends() {
        let mut machine = Simulated::new(START, 0x1000);
        let mut seen = [false; 5];
        for _ in 0..200 {
            let number = random_between(&mut machine, 10, 14);
            seen[(number - 10) as usize] = true;
        }
        assert_eq!(seen, [true; 5]);
        assert_eq!(random_between(&mut machine, 7, 7), 7);
        random_between(&mut machine, 0, u64::MAX);
    }

    #[test]
    fn overlapping_ranges_keep_their_content() {
        for (to, from) in [(0x100, 0x180), (0x180, 0x100), (0x100, 0x100)] {
            let mut machine = Simulated::new(START, 0x1000);
            for index in 0..0x20 {
                machine.write(START + from + index * WORD_SIZE, index as u64 + 1);
            }
            copy(&mut machine, START + to, START + from, 0x100);
            for index in 0..0x20 {
                assert_eq!(
                    machine.read(START + to + index * WORD_SIZE),
                    index as u64 + 1
                );
            }
        }
    }
}
