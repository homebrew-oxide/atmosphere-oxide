// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory settings as words, and where the boot ROM looks for them.
//!
//! The memories differ in a few words only, so there is one complete table for
//! each SoC and a list of changes for each kind of memory. The numbers are
//! upstream's. It never uses the tables 8 and 9 of Mariko, so they are left out.

pub(crate) mod erista;
pub(crate) mod erista_scratch;
pub(crate) mod mariko;
pub(crate) mod mariko_scratch;

/// The index of a word in the base table, and what it is instead.
pub(crate) struct Change(u16, u32);

pub(crate) fn apply(words: &mut [u32], changes: &[Change]) {
    for &Change(index, value) in changes {
        words[usize::from(index)] = value;
    }
}
