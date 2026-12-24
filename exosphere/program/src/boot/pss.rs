// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! RSA signatures of the boot configuration and of package 2.

use ams_crypto::constant_time_eq;
use ams_exo_boot::key_slots;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_se::{RSA_SIZE, SecurityEngine, Sha256Hash};
use ams_exo_soc::DmaMemory;
use ams_reg::Registers;

use crate::key_storage::RSA_PUBLIC_EXPONENT;

const HASH_SIZE: usize = size_of::<Sha256Hash>();
const SALT_SIZE: usize = 0x20;
/// The size of the masked part, which has zeros, a one and the salt.
const DATA_SIZE: usize = RSA_SIZE - HASH_SIZE - 1;
const TAIL: u8 = 0xBC;

/// Checks a PSS signature with SHA-256 and a salt of 32 bytes. This uses the
/// memory of the signature for the result, because the stack is small.
#[doc(alias = "VerifySignature")]
pub(super) fn verify_signature<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
    engine: &mut SecurityEngine<R, M>,
    modulus: &[u8; RSA_SIZE],
    signature: &mut [u8; RSA_SIZE],
    message: &[u8],
) -> bool {
    let slot = key_slots::RSA_TEMPORARY;
    engine.set_rsa_key(slot, modulus, &RSA_PUBLIC_EXPONENT);
    engine.modular_exponentiate(slot, signature);
    verify_padding(engine, signature, message)
}

#[doc(alias = "VerifyRsaPssSha256")]
fn verify_padding<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
    engine: &mut SecurityEngine<R, M>,
    encoded: &mut [u8; RSA_SIZE],
    message: &[u8],
) -> bool {
    let (data, tail) = encoded.split_at_mut(DATA_SIZE);
    let hash = &tail[..HASH_SIZE];
    let mut is_valid = tail[HASH_SIZE] == TAIL && data[0] & 0x80 == 0;

    let mut seed = [0; HASH_SIZE + 4];
    seed[..HASH_SIZE].copy_from_slice(hash);
    for (counter, block) in (0..).zip(data.chunks_mut(HASH_SIZE)) {
        seed[HASH_SIZE + 3] = counter;
        let mask = engine.sha256(&seed);
        block
            .iter_mut()
            .zip(mask)
            .for_each(|(byte, mask)| *byte ^= mask);
    }
    data[0] &= 0x7F;

    let (padding, salt) = data.split_at(DATA_SIZE - SALT_SIZE);
    is_valid &= matches!(padding, [zeros @ .., 1] if zeros.iter().all(|&byte| byte == 0));

    let mut signed = [0; 8 + HASH_SIZE + SALT_SIZE];
    signed[8..][..HASH_SIZE].copy_from_slice(&engine.sha256(message));
    signed[8 + HASH_SIZE..].copy_from_slice(salt);
    is_valid & constant_time_eq(&engine.sha256(&signed), hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Setup;

    /// Applies the padding, as a signer does before the private operation.
    pub fn encode(
        engine: &mut SecurityEngine<impl Registers<SecurityEngineBlock>, impl DmaMemory>,
        message: &[u8],
        salt: &[u8; SALT_SIZE],
    ) -> [u8; RSA_SIZE] {
        let mut signed = [0; 72];
        signed[8..40].copy_from_slice(&engine.sha256(message));
        signed[40..].copy_from_slice(salt);
        let hash = engine.sha256(&signed);
        let mut encoded = [0; RSA_SIZE];
        encoded[DATA_SIZE - SALT_SIZE - 1] = 1;
        encoded[DATA_SIZE - SALT_SIZE..DATA_SIZE].copy_from_slice(salt);
        for (counter, block) in encoded[..DATA_SIZE].chunks_mut(HASH_SIZE).enumerate() {
            let mask = engine.sha256(&[&hash[..], &[0, 0, 0, counter as u8]].concat());
            block
                .iter_mut()
                .zip(mask)
                .for_each(|(byte, mask)| *byte ^= mask);
        }
        encoded[0] &= 0x7F;
        encoded[DATA_SIZE..][..HASH_SIZE].copy_from_slice(&hash);
        encoded[RSA_SIZE - 1] = TAIL;
        encoded
    }

    #[test]
    fn checks_all_of_the_padding() {
        let mut setup = Setup::erista();
        let engine = &mut setup.monitor.devices.engine;
        let encoded = encode(engine, b"message", &[7; SALT_SIZE]);
        let mut verify = |change: &dyn Fn(&mut [u8; RSA_SIZE]), message: &[u8]| {
            let mut encoded = encoded;
            change(&mut encoded);
            verify_padding(engine, &mut encoded, message)
        };
        assert!(verify(&|_| {}, b"message"));
        assert!(!verify(&|_| {}, b"massage"));
        assert!(!verify(&|encoded| encoded[RSA_SIZE - 1] = 0xBB, b"message"));
        assert!(!verify(&|encoded| encoded[0] |= 0x80, b"message"));
        assert!(!verify(&|encoded| encoded[5] ^= 1, b"message"));
        assert!(!verify(&|encoded| encoded[190] ^= 1, b"message"));
        assert!(!verify(&|encoded| encoded[200] ^= 1, b"message"));
        assert!(!verify(&|encoded| encoded[230] ^= 1, b"message"));
    }

    #[test]
    fn uses_the_key() {
        let mut setup = Setup::erista();
        let engine = &mut setup.monitor.devices.engine;
        // With this modulus, the signature 1 decrypts to 1.
        assert!(!verify_signature(
            engine,
            &[0xFF; RSA_SIZE],
            &mut [1; RSA_SIZE],
            b""
        ));
        let (exponent, modulus) = setup.engine.rsa_slot(0);
        assert_eq!(exponent[0], 0x1_0001);
        assert_eq!(modulus, [u32::MAX; 64]);
    }
}
