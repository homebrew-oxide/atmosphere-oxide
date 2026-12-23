// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Access to memory that others use too, or that is mapped like a device.

use core::ptr;

const WORD_SIZE: usize = size_of::<u32>();

/// # Safety
///
/// The word must be aligned and mapped, and no reference to it may exist.
pub unsafe fn read_word(address: usize) -> u32 {
    let word = ptr::with_exposed_provenance::<u32>(address);
    // SAFETY: The caller promises this.
    unsafe { word.read_volatile() }
}

/// # Safety
///
/// As for [`read_word`].
pub unsafe fn write_word(address: usize, value: u32) {
    let word = ptr::with_exposed_provenance_mut::<u32>(address);
    // SAFETY: The caller promises this.
    unsafe { word.write_volatile(value) }
}

/// Copies `size` bytes in words.
///
/// # Safety
///
/// Both ranges must be aligned and mapped, and no reference to them may exist.
pub unsafe fn copy_words(target: usize, source: usize, size: usize) {
    for offset in (0..size).step_by(WORD_SIZE) {
        // SAFETY: The word is in the first range.
        let word = unsafe { read_word(source + offset) };
        // SAFETY: The word is in the second range.
        unsafe { write_word(target + offset, word) };
    }
}

/// Fills `output` with the words from `source` on.
///
/// # Safety
///
/// The words must be aligned and mapped, and no reference to them may exist.
pub unsafe fn read_words(source: usize, output: &mut [u32]) {
    for (index, word) in output.iter_mut().enumerate() {
        // SAFETY: The caller promises this.
        *word = unsafe { read_word(source + index * WORD_SIZE) };
    }
}

/// Clears `size` bytes, also if nothing reads them again.
///
/// # Safety
///
/// The range must be aligned and mapped, and no reference to it may exist.
pub unsafe fn clear(start: usize, size: usize) {
    for offset in (0..size).step_by(WORD_SIZE) {
        // SAFETY: The caller promises this.
        unsafe { write_word(start + offset, 0) };
    }
}
