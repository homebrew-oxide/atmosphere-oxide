// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Upstream's timings as words, and the data that the training sends.
//!
//! The memories differ in a few words only, so there is one complete table for
//! each SoC and a list of changes for each kind of memory.

pub(crate) mod erista;
pub(crate) mod mariko;
mod patterns;

pub(crate) use patterns::PATTERNS;

/// The index of a word in the base table, and what it is instead.
pub(crate) struct Change(u16, u32);

/// Data for the training, and which of it goes out inverted.
#[doc(alias = "EmcRamTrainingPattern")]
pub(crate) struct Pattern {
    /// The four bytes of a word are always equal.
    pub(crate) data: [u8; 0x100],
    pub(crate) inversion: [u8; 0x100],
}

/// Writes the table to `words` with the changes for a kind of memory.
pub(crate) fn load(words: &mut [u32], base: &[u32], changes: &[Change]) {
    words.copy_from_slice(base);
    for &Change(index, value) in changes {
        words[usize::from(index)] = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::fingerprint;

    #[test]
    fn patterns_are_the_ones_of_upstream() {
        let words = PATTERNS.iter().flat_map(|pattern| {
            let data = pattern
                .data
                .iter()
                .map(|&data| u32::from_le_bytes([data; 4]));
            let inversion = pattern.inversion.as_chunks::<4>().0.iter();
            data.chain(inversion.map(|&bytes| u32::from_le_bytes(bytes)))
        });
        assert_eq!(fingerprint(words), 0xF329_10ED_4BBB_09BD);
    }
}
