// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! RSA signatures with PKCS #1 v1.5 padding.

use super::RsaKey;
use crate::bytes::constant_time_eq;
use crate::hash::Digest;

/// Checks a signature of a message with the given hash.
#[must_use]
#[doc(alias = "RsaPkcs1Verifier")]
#[doc(alias = "RsaPkcs1Sha256Verifier")]
pub fn verify<H: Digest, const WORDS: usize>(
    key: &RsaKey<WORDS>,
    signature: &[u8],
    hash: &H::Output,
) -> bool {
    let mut buffer = [[0; 4]; WORDS];
    let message = buffer.as_flattened_mut();
    let mut expected = [[0; 4]; WORDS];
    let expected = expected.as_flattened_mut();
    if signature.len() != message.len() || !pad::<H>(expected, hash) {
        return false;
    }
    message.copy_from_slice(signature);
    key.apply(message);
    constant_time_eq(message, expected)
}

/// Hashes a message and checks its signature.
#[must_use]
#[doc(alias = "VerifyRsa2048Pkcs1Sha256")]
pub fn verify_message<H: Digest, const WORDS: usize>(
    key: &RsaKey<WORDS>,
    signature: &[u8],
    message: &[u8],
) -> bool {
    verify::<H, WORDS>(key, signature, &H::digest(message))
}

/// Writes the padded hash that a signature decrypts to.
///
/// Returns whether the hash fits.
#[doc(alias = "BuildPad")]
pub fn pad<H: Digest>(output: &mut [u8], hash: &H::Output) -> bool {
    let Some(padding) = (output.len()).checked_sub(3 + H::ASN1_IDENTIFIER.len() + H::HASH_SIZE)
    else {
        return false;
    };
    output.fill(0xFF);
    output[..2].copy_from_slice(&[0, 1]);
    output[2 + padding] = 0;
    let (identifier, digest) = output[3 + padding..].split_at_mut(H::ASN1_IDENTIFIER.len());
    identifier.copy_from_slice(H::ASN1_IDENTIFIER);
    digest.copy_from_slice(hash.as_ref());
    true
}
