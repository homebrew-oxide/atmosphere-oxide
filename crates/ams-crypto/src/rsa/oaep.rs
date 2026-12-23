// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! RSA encryption with OAEP padding.

use super::mgf::mgf1_xor;
use super::{RsaKey, data_offset};
use crate::bytes::{clear, constant_time_eq};
use crate::hash::Digest;

/// The message is longer than the modulus size minus twice the hash size and
/// two bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageTooLong;

/// Encrypts a message.
///
/// `label` is the hash of the label, usually of the empty string. `seed` must
/// be random.
///
/// # Panics
///
/// Panics if `output` does not have the size of the key.
#[doc(alias = "RsaOaepEncryptor")]
#[doc(alias = "EncryptRsa2048OaepSha256")]
pub fn encrypt<H: Digest, const WORDS: usize>(
    key: &RsaKey<WORDS>,
    output: &mut [u8],
    message: &[u8],
    label: &H::Output,
    seed: &H::Output,
) -> Result<(), MessageTooLong> {
    pad::<H>(output, message, label, seed)?;
    key.apply(output);
    Ok(())
}

/// Decrypts a message and returns its size, or `None` if the padding is wrong.
///
/// A message that is larger than `output` is cut.
///
/// # Panics
///
/// Panics if `output` is empty or if the size of the key does not leave room
/// for a padded message.
#[doc(alias = "RsaOaepDecryptor")]
#[doc(alias = "DecryptRsa2048OaepSha256")]
pub fn decrypt<H: Digest, const WORDS: usize>(
    key: &RsaKey<WORDS>,
    output: &mut [u8],
    ciphertext: &[u8],
    label: &H::Output,
) -> Option<usize> {
    let mut buffer = [[0; 4]; WORDS];
    let message = buffer.as_flattened_mut();
    if ciphertext.len() != message.len() {
        return None;
    }
    message.copy_from_slice(ciphertext);
    key.apply(message);
    let size = unpad::<H>(output, message, label);
    clear(message);
    size
}

/// Pads a message to the size of `output`.
#[doc(alias = "Encode")]
pub fn pad<H: Digest>(
    output: &mut [u8],
    message: &[u8],
    label: &H::Output,
    seed: &H::Output,
) -> Result<(), MessageTooLong> {
    let zeros = (output.len())
        .checked_sub(2 * H::HASH_SIZE + 2 + message.len())
        .ok_or(MessageTooLong)?;
    output[0] = 0;
    let (masked_seed, data) = output[1..].split_at_mut(H::HASH_SIZE);
    masked_seed.copy_from_slice(seed.as_ref());
    let (hash, rest) = data.split_at_mut(H::HASH_SIZE);
    hash.copy_from_slice(label.as_ref());
    rest[..zeros].fill(0);
    rest[zeros] = 1;
    rest[zeros + 1..].copy_from_slice(message);

    mgf1_xor::<H>(data, masked_seed);
    mgf1_xor::<H>(masked_seed, data);
    Ok(())
}

/// Removes the padding of a decrypted message, which it unmasks in place.
///
/// Returns the size of the message like [`decrypt`].
#[doc(alias = "Decode")]
#[doc(alias = "DecodeRsa2048OaepSha256")]
pub fn unpad<H: Digest>(output: &mut [u8], message: &mut [u8], label: &H::Output) -> Option<usize> {
    assert!(!output.is_empty(), "no room for the message");
    assert!(
        message.len() >= 2 * H::HASH_SIZE + 3,
        "padded message too short"
    );
    let (head, rest) = message.split_at_mut(1);
    let (seed, data) = rest.split_at_mut(H::HASH_SIZE);
    mgf1_xor::<H>(seed, data);
    mgf1_xor::<H>(data, seed);

    let (hash, rest) = data.split_at(H::HASH_SIZE);
    let offset = data_offset(rest);
    let is_valid = constant_time_eq(hash, label.as_ref()) & (head[0] == 0) & (offset != 0);
    is_valid.then(|| {
        let message = &rest[offset..];
        let size = message.len().min(output.len());
        output[..size].copy_from_slice(&message[..size]);
        size
    })
}
