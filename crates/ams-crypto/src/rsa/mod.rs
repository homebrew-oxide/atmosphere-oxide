// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

pub(crate) mod mgf;
pub mod oaep;
pub mod pkcs1;
pub mod pss;

use crate::bignum::{self, Modulus};
use crate::bytes::clear;

/// Why an [`RsaKey`] is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RsaKeyError {
    InvalidModulus,
    InvalidExponent,
}

/// The modulus and one exponent of an RSA key of up to `WORDS * 32` bits.
///
/// The exponent is the public one to verify or encrypt, or the private one to
/// decrypt. Messages are always `WORDS * 4` bytes long.
#[derive(Clone)]
#[doc(alias = "RsaCalculator")]
pub struct RsaKey<const WORDS: usize> {
    modulus: Modulus<WORDS>,
    exponent: [u32; WORDS],
}

impl<const WORDS: usize> RsaKey<WORDS> {
    /// The size of the modulus and of messages in bytes.
    pub const SIZE: usize = WORDS * 4;

    /// Creates a key from big endian numbers.
    #[doc(alias = "Initialize")]
    pub fn new(modulus: &[u8], exponent: &[u8]) -> Result<Self, RsaKeyError> {
        let modulus = bignum::from_be_bytes(modulus)
            .and_then(|modulus| Modulus::new(&modulus))
            .ok_or(RsaKeyError::InvalidModulus)?;
        let exponent = bignum::from_be_bytes(exponent)
            .filter(|exponent| bignum::significant_words(exponent) > 0)
            .ok_or(RsaKeyError::InvalidExponent)?;
        Ok(Self { modulus, exponent })
    }

    /// Replaces a big endian message by its power modulo the modulus.
    ///
    /// # Panics
    ///
    /// Panics if the message is not [`Self::SIZE`] bytes long.
    #[doc(alias = "ExpMod")]
    pub fn apply(&self, message: &mut [u8]) {
        assert_eq!(message.len(), Self::SIZE, "invalid message size");
        let mut base = [0; WORDS];
        for (word, bytes) in base.iter_mut().zip(message.as_rchunks().1.iter().rev()) {
            *word = u32::from_be_bytes(*bytes);
        }
        let mut result = self.modulus.pow(&base, &self.exponent);
        bignum::to_be_bytes(&result, message);
        clear(&mut base);
        clear(&mut result);
    }
}

impl<const WORDS: usize> Drop for RsaKey<WORDS> {
    fn drop(&mut self) {
        clear(&mut self.exponent);
    }
}

impl<const WORDS: usize> core::fmt::Debug for RsaKey<WORDS> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RsaKey").finish_non_exhaustive()
    }
}

/// Finds the data behind zeros and a one without a branch on the content.
///
/// Returns zero if there is no one or if another byte comes first.
fn data_offset(padded: &[u8]) -> usize {
    let (mut offset, mut looking, mut invalid) = (0, usize::MAX, 0);
    for (i, &byte) in padded.iter().enumerate() {
        let is_one = usize::from(byte == 1).wrapping_neg();
        let is_zero = usize::from(byte == 0).wrapping_neg();
        offset |= looking & is_one & (i + 1);
        looking &= !is_one;
        invalid |= looking & !is_zero;
    }
    offset & !(looking | invalid)
}
