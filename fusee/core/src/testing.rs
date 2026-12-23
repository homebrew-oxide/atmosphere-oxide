// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console with made up keys, and encryption for test data. The programs only
//! decrypt.

use std::vec;
use std::vec::Vec;

use ams_crypto::{Aes128, BlockCipher, Ctr};
use ams_exo_boot::key_generation::COUNT;
use ams_exo_boot::{Package2Meta, key_slots};
use ams_exo_mock::{Block, Bus};
use ams_exo_se::SecurityEngine;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_se_model::{ModelMemory, SecurityEngineModel};
use ams_exo_soc::fuse::SocType;
use bytemuck::Zeroable;

use crate::Result;
use crate::keys::{Console, KeySources, Keys};

pub fn encrypt(key: &[u8; 16], block: &[u8; 16]) -> [u8; 16] {
    let mut block = *block;
    Aes128::new(key).encrypt_block(&mut block);
    block
}

pub fn decrypt(key: &[u8; 16], block: &[u8; 16]) -> [u8; 16] {
    let mut block = *block;
    Aes128::new(key).decrypt_block(&mut block);
    block
}

pub fn encrypt_cbc(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    let mut last = *iv;
    for block in data.as_chunks_mut().0 {
        last = encrypt(
            key,
            &std::array::from_fn(|index| block[index] ^ last[index]),
        );
        *block = last;
    }
}

pub fn made_up_key(number: u8) -> [u8; 16] {
    std::array::from_fn(|index| number.wrapping_mul(0x35) ^ (index as u8 * 7))
}

/// The description of a package with these payloads.
pub fn package2_meta(generation: usize, payloads: &[&[u8]; 3]) -> Package2Meta {
    let sizes = payloads.map(|payload| payload.len() as u32);
    let mut counter = [0; 16];
    counter[..4].copy_from_slice(&(0x200 + sizes.iter().sum::<u32>()).to_le_bytes());
    counter[4] = generation as u8 + 1;
    let mut meta = Package2Meta::with_header_iv(counter);
    meta.magic = Package2Meta::MAGIC;
    meta.entrypoint = 0x6_0000;
    meta.payload_sizes = sizes;
    // They are next to each other.
    let mut offset = 0x6_0000;
    for (start, size) in meta.payload_offsets.iter_mut().zip(sizes) {
        *start = offset;
        offset += size.next_multiple_of(0x1000);
    }
    meta.payload_ivs = [[1; 16], [2; 16], [3; 16]];
    meta
}

/// Encrypts a package with the master key of a generation.
pub fn package2(console: &TestConsole, generation: usize, payloads: &[&[u8]; 3]) -> Vec<u8> {
    let key = decrypt(
        &console.master_keys[generation],
        &console.sources.package2_key,
    );
    let crypt = |counter: &[u8; 16], data: &mut [u8]| {
        Ctr::new(Aes128::new(&key), counter).apply(data);
    };
    let meta = package2_meta(generation, payloads);
    let counter = meta.header_iv();
    let mut package = vec![0x99; 0x100];
    let start = package.len();
    package.extend(bytemuck::bytes_of(&meta));
    crypt(&counter, &mut package[start..]);
    package[start..][..16].copy_from_slice(&counter);
    for (payload, counter) in payloads.iter().zip(&meta.payload_ivs) {
        let start = package.len();
        package.extend_from_slice(payload);
        crypt(counter, &mut package[start..]);
    }
    package
}

/// A console with keys that fit together. Nothing uses them outside of the
/// tests.
pub struct TestConsole {
    pub model: SecurityEngineModel,
    pub engine: SecurityEngine<Block<SecurityEngineBlock>, ModelMemory>,
    pub sources: KeySources,
    pub console: Console,
    pub master_keys: [[u8; 16]; COUNT],
}

impl std::fmt::Debug for TestConsole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestConsole")
            .field("console", &self.console)
            .finish_non_exhaustive()
    }
}

impl TestConsole {
    /// The keys 1, 2 and 3 are those that only the hardware knows.
    pub fn erista() -> Self {
        let mut console = Self::new(SocType::Erista);
        console
            .model
            .set_aes_key(key_slots::TSEC.index(), &made_up_key(2));
        let root = key_slots::TSEC_ROOT.index();
        console.model.set_aes_key(root, &made_up_key(3));
        let kek = decrypt(&made_up_key(3), &console.sources.erista_master_kek);
        console.sources.master_key = encrypt(&kek, &console.master_keys[COUNT - 1]);
        console
    }

    pub fn mariko() -> Self {
        let mut console = Self::new(SocType::Mariko);
        let kek = key_slots::MARIKO_KEK.index();
        console.model.set_aes_key(kek, &made_up_key(3));
        let kek = decrypt(&made_up_key(3), &console.sources.mariko_master_kek);
        console.sources.master_key = encrypt(&kek, &console.master_keys[COUNT - 1]);
        console
    }

    fn new(soc_type: SocType) -> Self {
        let memory = ModelMemory::new();
        let model = SecurityEngineModel::new(&Bus::new(), "se", &memory);
        model.set_aes_key(key_slots::SECURE_BOOT.index(), &made_up_key(1));
        let master_keys = std::array::from_fn(|index| made_up_key(0x40 + index as u8));
        let mut number = 0x80;
        let mut sources = KeySources::zeroed();
        for source in bytemuck::bytes_of_mut(&mut sources).as_chunks_mut().0 {
            *source = made_up_key(number);
            number = number.wrapping_add(1);
        }
        sources.master_keys[0] = encrypt(&master_keys[0], &[0; 16]);
        for index in 1..COUNT {
            sources.master_keys[index] = encrypt(&master_keys[index], &master_keys[index - 1]);
        }
        Self {
            engine: SecurityEngine::new(model.registers(), None, memory),
            model,
            sources,
            console: Console {
                soc_type,
                is_production: true,
                device_unique_key_generation: 1,
            },
            master_keys,
        }
    }

    pub fn derive(&mut self) -> Result<Keys> {
        Keys::derive(&mut self.engine, &self.sources, &self.console)
    }
}
