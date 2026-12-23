// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! RSA signatures with PSS padding.

use super::mgf::mgf1_xor;
use super::{RsaKey, data_offset};
use crate::bytes::constant_time_eq;
use crate::hash::Digest;

/// Checks a signature of a message with the given hash.
///
/// The salt can have any size but zero.
#[must_use]
#[doc(alias = "VerifyWithHash")]
#[doc(alias = "RsaPssVerifier")]
#[doc(alias = "VerifyRsa2048PssSha256WithHash")]
pub fn verify<H: Digest, const WORDS: usize>(
    key: &RsaKey<WORDS>,
    signature: &[u8],
    hash: &H::Output,
) -> bool {
    let mut buffer = [[0; 4]; WORDS];
    let message = buffer.as_flattened_mut();
    if signature.len() != message.len() {
        return false;
    }
    message.copy_from_slice(signature);
    key.apply(message);
    verify_padding::<H>(message, hash)
}

/// Hashes a message and checks its signature.
#[must_use]
#[doc(alias = "VerifyRsa2048PssSha256")]
pub fn verify_message<H: Digest, const WORDS: usize>(
    key: &RsaKey<WORDS>,
    signature: &[u8],
    message: &[u8],
) -> bool {
    verify::<H, WORDS>(key, signature, &H::digest(message))
}

/// Checks the padding of a decrypted signature, which it unmasks in place.
///
/// Hardware that does the exponentiation itself needs only this part.
#[must_use]
pub fn verify_padding<H: Digest>(message: &mut [u8], hash: &H::Output) -> bool {
    let Some((tail, rest)) = message.split_last_mut() else {
        return false;
    };
    let Some(data_len) = rest.len().checked_sub(H::HASH_SIZE).filter(|&len| len > 0) else {
        return false;
    };
    let (data, expected) = rest.split_at_mut(data_len);
    mgf1_xor::<H>(data, expected);
    data[0] &= 0x7F;

    let offset = data_offset(data);
    let salt = &data[offset..];
    let mut digest = H::new();
    digest.update(&[0; 8]);
    digest.update(hash.as_ref());
    digest.update(salt);

    let matches = constant_time_eq(digest.finish().as_ref(), expected);
    let has_salt = !salt.is_empty() && offset != 0;
    matches & has_salt & (*tail == 0xBC)
}
