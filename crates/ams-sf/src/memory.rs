// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Copies from and to memory that another process can change at any time.
//!
//! Every access is volatile, so the compiler neither repeats nor invents one. A value can change
//! between two copies, but one copy never changes.

#![allow(unsafe_code)]

const WORD: usize = size_of::<u64>();

/// Copies out of shared memory.
///
/// # Safety
///
/// The source must be mapped, readable and as long as the target.
pub unsafe fn read(source: *const u8, target: &mut [u8]) {
    let head = source.align_offset(WORD).min(target.len());
    let (head, rest) = target.split_at_mut(head);
    let (words, tail) = rest.as_chunks_mut::<WORD>();
    let mut source = source;
    for byte in head {
        // SAFETY: The source is as long as the target.
        *byte = unsafe { source.read_volatile() };
        source = source.wrapping_add(1);
    }
    for word in words {
        // SAFETY: The source is as long as the target, and aligned after the head.
        *word = unsafe { source.cast::<u64>().read_volatile() }.to_ne_bytes();
        source = source.wrapping_add(WORD);
    }
    for byte in tail {
        // SAFETY: The source is as long as the target.
        *byte = unsafe { source.read_volatile() };
        source = source.wrapping_add(1);
    }
}

/// Copies into shared memory.
///
/// # Safety
///
/// The target must be mapped, writable and as long as the source.
pub unsafe fn write(target: *mut u8, source: &[u8]) {
    let head = target.align_offset(WORD).min(source.len());
    let (head, rest) = source.split_at(head);
    let (words, tail) = rest.as_chunks::<WORD>();
    let mut target = target;
    for &byte in head {
        // SAFETY: The target is as long as the source.
        unsafe { target.write_volatile(byte) };
        target = target.wrapping_add(1);
    }
    for &word in words {
        // SAFETY: The target is as long as the source, and aligned after the head.
        unsafe {
            target
                .cast::<u64>()
                .write_volatile(u64::from_ne_bytes(word))
        };
        target = target.wrapping_add(WORD);
    }
    for &byte in tail {
        // SAFETY: The target is as long as the source.
        unsafe { target.write_volatile(byte) };
        target = target.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_every_length_and_alignment() {
        let source: [u8; 48] = core::array::from_fn(|index| index as u8 + 1);
        for offset in 0..9 {
            for length in 0..=source.len() - offset {
                let bytes = &source[offset..offset + length];
                let mut target = [0; 48];
                // SAFETY: Both are parts of arrays.
                unsafe { read(bytes.as_ptr(), &mut target[..length]) };
                assert_eq!(&target[..length], bytes);
                assert!(target[length..].iter().all(|&byte| byte == 0));

                let mut target = [0; 64];
                // SAFETY: Both are parts of arrays.
                unsafe { write(target[offset..].as_mut_ptr(), &source[..length]) };
                assert_eq!(&target[offset..offset + length], &source[..length]);
                assert!(target[offset + length..].iter().all(|&byte| byte == 0));
                assert!(target[..offset].iter().all(|&byte| byte == 0));
            }
        }
    }
}
