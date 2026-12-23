// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#![cfg(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "aes",
    target_feature = "sha2"
))]

use ams_crypto::{Block, Digest, KeyInit, Software};
use ams_crypto_arm64 as arm64;

fn check_aes<A: KeyInit<Key = [u8; N]>, B: KeyInit<Key = [u8; N]>, const N: usize>() {
    let key = std::array::from_fn(|i| (i * 37 + 1) as u8);
    let (hardware, software) = (A::new(&key), B::new(&key));
    let blocks: Vec<Block> = (0..19u8).map(|i| [i.wrapping_mul(29); 16]).collect();
    for len in 0..blocks.len() {
        let (mut a, mut b) = (blocks[..len].to_vec(), blocks[..len].to_vec());
        hardware.encrypt_blocks(&mut a);
        software.encrypt_blocks(&mut b);
        assert_eq!(a, b);
        hardware.decrypt_blocks(&mut a);
        assert_eq!(a, blocks[..len]);
    }
}

#[test]
fn aes_matches() {
    check_aes::<arm64::Aes128, ams_crypto::Aes128, 16>();
    check_aes::<arm64::Aes192, ams_crypto::Aes192, 24>();
    check_aes::<arm64::Aes256, ams_crypto::Aes256, 32>();

    let key = [7; 32];
    assert_eq!(
        arm64::Aes256::new(&key).round_keys(),
        ams_crypto::Aes256::new(&key).round_keys()
    );
}

#[test]
fn hashes_match() {
    let data: Vec<u8> = (0..500u32).map(|i| (i * 7) as u8).collect();
    for len in 0..data.len() {
        let data = &data[..len];
        assert_eq!(
            arm64::Sha1::digest(data),
            ams_crypto::Sha1::<Software>::digest(data)
        );
        assert_eq!(
            arm64::Sha256::digest(data),
            ams_crypto::Sha256::<Software>::digest(data)
        );
    }
}
