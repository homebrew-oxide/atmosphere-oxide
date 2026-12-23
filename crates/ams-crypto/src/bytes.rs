// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

/// A byte array of any size, for keys and hashes.
pub trait ByteArray:
    Copy + Eq + fmt::Debug + AsRef<[u8]> + AsMut<[u8]> + for<'a> TryFrom<&'a [u8]>
{
    const ZERO: Self;
    const LEN: usize;
}

impl<const N: usize> ByteArray for [u8; N] {
    const ZERO: Self = [0; N];
    const LEN: usize = N;
}

/// Compares two slices without a branch on their content.
///
/// Slices of different lengths are not equal.
#[doc(alias = "IsSameBytes")]
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let difference = a.iter().zip(b).fold(0, |acc, (a, b)| acc | (a ^ b));
    core::hint::black_box(difference) == 0
}

/// Overwrites a secret with zeros.
///
/// The compiler sees the zeros as used, so it keeps the write.
#[doc(alias = "ClearMemory")]
pub fn clear<T: Copy + Default>(secret: &mut [T]) {
    secret.fill(T::default());
    core::hint::black_box(secret);
}

pub(crate) fn xor(target: &mut [u8], source: &[u8]) {
    for (target, source) in target.iter_mut().zip(source) {
        *target ^= source;
    }
}
