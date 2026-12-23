// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_crypto::constant_time_eq;
use ams_exo_soc::DmaMemory;
use ams_reg::Registers;

use crate::SecurityEngine;
use crate::hash::Sha256Hash;
use crate::registers::SecurityEngineBlock;
use crate::rsa::RSA_SIZE;

const HASH_SIZE: usize = size_of::<Sha256Hash>();
const DATA_SIZE: usize = RSA_SIZE - 1 - HASH_SIZE;

/// Returns the start of the message after a padding of zeros and a one.
///
/// The time that this takes does not depend on the data.
fn message_offset(padded: &[u8]) -> Option<usize> {
    let mut offset = 0;
    let mut is_searching = 1;
    let mut is_invalid = 0;
    for (end, &byte) in (1..).zip(padded) {
        let is_zero = u32::from(byte == 0);
        let is_one = u32::from(byte == 1);
        offset += (is_searching & is_one) * end;
        is_searching &= !is_one;
        is_invalid |= is_searching & !is_zero;
    }
    // Upstream accepts padding without a one and takes all of it as the message.
    ((is_invalid | is_searching) & 1 == 0).then_some(offset as usize)
}

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> SecurityEngine<R, M> {
    #[doc(alias = "ApplyMGF1")]
    fn apply_mgf1(&mut self, output: &mut [u8], seed: &[u8]) {
        let mut buffer = [0; DATA_SIZE + 4];
        let buffer = &mut buffer[..seed.len() + 4];
        buffer[..seed.len()].copy_from_slice(seed);
        for (counter, chunk) in (0u32..).zip(output.chunks_mut(HASH_SIZE)) {
            buffer[seed.len()..].copy_from_slice(&counter.to_be_bytes());
            let mask = self.sha256(buffer);
            for (byte, mask) in chunk.iter_mut().zip(mask) {
                *byte ^= mask;
            }
        }
    }

    /// Decodes an RSA result with OAEP padding and overwrites it on the way.
    ///
    /// Returns the size of the message in `output`, which is zero if the
    /// padding is wrong.
    #[doc(alias = "DecodeRsaOaepSha256")]
    pub fn decode_rsa_oaep_sha256(
        &mut self,
        output: &mut [u8],
        encoded: &mut [u8; RSA_SIZE],
        label_digest: &Sha256Hash,
    ) -> usize {
        let [head, rest @ ..] = encoded;
        let is_head_valid = *head == 0;
        let (seed, data) = rest.split_at_mut(HASH_SIZE);
        self.apply_mgf1(seed, data);
        self.apply_mgf1(data, seed);

        let (digest, padded) = data.split_at(HASH_SIZE);
        let is_digest_valid = constant_time_eq(label_digest, digest);
        let offset = message_offset(padded);
        let message = match offset {
            Some(offset) if is_head_valid & is_digest_valid => &padded[offset..],
            _ => &[],
        };
        let size = message.len().min(output.len());
        output[..size].copy_from_slice(&message[..size]);
        size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_messages() {
        assert_eq!(message_offset(&[0, 0, 1, 5, 6]), Some(3));
        assert_eq!(message_offset(&[1, 1, 0]), Some(1));
        assert_eq!(message_offset(&[0, 2, 1, 5]), None);
        assert_eq!(message_offset(&[0, 0]), None);
    }
}
