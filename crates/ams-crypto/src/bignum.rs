// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Modular exponentiation of large numbers.
//!
//! Numbers are arrays of 32-bit words with the lowest word first. The timing
//! depends on the values.

use crate::bytes::clear;

/// Reads a big endian number. Returns `None` if it does not fit.
#[doc(alias = "Import")]
pub fn from_be_bytes<const WORDS: usize>(bytes: &[u8]) -> Option<[u32; WORDS]> {
    let mut words = [0; WORDS];
    for (i, &byte) in bytes.iter().rev().enumerate() {
        match words.get_mut(i / 4) {
            Some(word) => *word |= u32::from(byte) << (i % 4 * 8),
            None if byte == 0 => {}
            None => return None,
        }
    }
    Some(words)
}

/// Writes a number in big endian order, cut or extended to the output size.
#[doc(alias = "Export")]
pub fn to_be_bytes(words: &[u32], bytes: &mut [u8]) {
    let mut source = words.iter().flat_map(|word| word.to_le_bytes());
    for byte in bytes.iter_mut().rev() {
        *byte = source.next().unwrap_or(0);
    }
}

/// Returns the number of words up to the highest one that is not zero.
#[doc(alias = "CountWords")]
pub fn significant_words(words: &[u32]) -> usize {
    words
        .iter()
        .rposition(|&word| word != 0)
        .map_or(0, |i| i + 1)
}

/// A modulus, shifted so that its highest bit is set.
#[derive(Clone, Debug)]
pub struct Modulus<const WORDS: usize> {
    shifted: [u32; WORDS],
    len: usize,
    shift: u32,
}

impl<const WORDS: usize> Modulus<WORDS> {
    /// Prepares a modulus. Returns `None` for zero.
    pub fn new(words: &[u32; WORDS]) -> Option<Self> {
        let len = significant_words(words);
        let shift = words[len.checked_sub(1)?].leading_zeros();
        let mut shifted = *words;
        shift_left(&mut shifted, shift);
        Some(Self {
            shifted,
            len,
            shift,
        })
    }

    /// Returns `base` to the power of `exponent` modulo this number.
    #[doc(alias = "ExpMod")]
    pub fn pow(&self, base: &[u32; WORDS], exponent: &[u32]) -> [u32; WORDS] {
        let mut one = [0; WORDS];
        one[0] = 1;
        // The remainder of one is zero for the modulus one.
        let one = self.mul(&one, &one);

        // The powers of the base for each value of two exponent bits.
        let mut powers = [one; 4];
        for i in 1..4 {
            powers[i] = self.mul(&powers[i - 1], &self.reduce_base(base));
        }

        let mut result = one;
        let mut started = false;
        for &word in exponent.iter().rev() {
            for shift in (0..32).step_by(2).rev() {
                let window = (word >> shift & 3) as usize;
                if started {
                    result = self.mul(&result, &result);
                    result = self.mul(&result, &result);
                }
                if window != 0 {
                    started = true;
                    result = self.mul(&result, &powers[window]);
                }
            }
        }
        powers.iter_mut().for_each(|power| clear(power));
        result
    }

    fn reduce_base(&self, base: &[u32; WORDS]) -> [u32; WORDS] {
        let mut value = [*base, [0; WORDS]];
        shift_left(value.as_flattened_mut(), self.shift);
        self.remainder(value)
    }

    /// Multiplies two numbers of which at least `a` is below the modulus.
    #[doc(alias = "MultMod")]
    fn mul(&self, a: &[u32; WORDS], b: &[u32; WORDS]) -> [u32; WORDS] {
        let mut product = [[0; WORDS]; 2];
        let words = product.as_flattened_mut();
        for (i, &a) in a.iter().enumerate() {
            let mut carry = 0;
            for (word, &b) in words[i..].iter_mut().zip(b) {
                let sum = u64::from(a) * u64::from(b) + u64::from(*word) + carry;
                *word = sum as u32;
                carry = sum >> 32;
            }
            words[i + WORDS] = carry as u32;
        }
        shift_left(words, self.shift);
        self.remainder(product)
    }

    /// Divides a shifted number and returns the remainder, shifted back.
    ///
    /// This is algorithm D of Knuth without storing the quotient.
    fn remainder(&self, mut value: [[u32; WORDS]; 2]) -> [u32; WORDS] {
        let words = value.as_flattened_mut();
        let divisor = &self.shifted[..self.len];
        let top = u64::from(divisor[self.len - 1]);
        let second = self.len.checked_sub(2).map_or(0, |i| u64::from(divisor[i]));

        for j in (0..words.len() - self.len).rev() {
            let part = &mut words[j..=j + self.len];
            let high = u64::from(part[self.len]) << 32 | u64::from(part[self.len - 1]);
            let next = self.len.checked_sub(2).map_or(0, |i| u64::from(part[i]));
            let mut quotient = (high / top).min(u64::from(u32::MAX));
            let mut rest = high - quotient * top;
            while rest >> 32 == 0 && quotient * second > (rest << 32 | next) {
                quotient -= 1;
                rest += top;
            }

            if subtract_product(part, divisor, quotient) {
                let mut carry = 0;
                for (word, &divisor) in part.iter_mut().zip(divisor.iter().chain(&[0])) {
                    let sum = u64::from(*word) + u64::from(divisor) + carry;
                    *word = sum as u32;
                    carry = sum >> 32;
                }
            }
        }

        let mut remainder = [0; WORDS];
        remainder[..self.len].copy_from_slice(&words[..self.len]);
        shift_right(&mut remainder, self.shift);
        remainder
    }
}

/// Subtracts `divisor * factor` and returns whether that needed a borrow.
fn subtract_product(value: &mut [u32], divisor: &[u32], factor: u64) -> bool {
    let mut borrow = 0;
    for (word, &divisor) in value.iter_mut().zip(divisor.iter().chain(&[0])) {
        let product = u64::from(divisor) * factor + borrow;
        let (difference, underflow) = word.overflowing_sub(product as u32);
        *word = difference;
        borrow = (product >> 32) + u64::from(underflow);
    }
    borrow != 0
}

fn shift_left(words: &mut [u32], shift: u32) {
    let mut carry = 0;
    for word in words {
        let shifted = u64::from(*word) << shift | carry;
        *word = shifted as u32;
        carry = shifted >> 32;
    }
}

fn shift_right(words: &mut [u32], shift: u32) {
    let mut carry = 0;
    for word in words.iter_mut().rev() {
        let joined = carry << 32 | u64::from(*word);
        carry = u64::from(*word);
        *word = (joined >> shift) as u32;
    }
}
