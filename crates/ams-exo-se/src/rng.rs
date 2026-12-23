// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_soc::DmaMemory;
use ams_reg::Registers;
use ams_tegra::Switch;

use crate::SecurityEngine;
use crate::aes::{AES_BLOCK_SIZE, AesBlock, AesKeySlot};
use crate::execute::{Aligned, Buffers, Engine};
use crate::registers::{
    self as regs, Core, DecryptAlgorithm, Destination, EncryptAlgorithm, InputSelect, Operation,
    RngMode, RngSource, SecurityEngineBlock, WordQuad,
};

/// The generator takes new entropy after 70000 blocks.
#[doc(alias = "RngReseedInterval")]
const RESEED_INTERVAL: u32 = 70001;

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> Engine<'_, R, M> {
    /// Makes the engine encrypt random data.
    pub fn configure_random_input(&self, destination: Destination) {
        self.registers.write_fields(
            regs::CONFIG,
            regs::CONFIG_ENC_ALG.value(EncryptAlgorithm::Rng)
                | regs::CONFIG_DEC_ALG.value(DecryptAlgorithm::Nop)
                | regs::CONFIG_DST.value(destination),
        );
        self.registers.write_fields(
            regs::CRYPTO_CONFIG,
            regs::CRYPTO_CONFIG_CORE_SEL.value(Core::Encrypt)
                | regs::CRYPTO_CONFIG_INPUT_SEL.value(InputSelect::Random),
        );
    }

    #[doc(alias = "ConfigRng")]
    fn configure_rng(&self, destination: Destination, mode: RngMode) {
        self.configure_random_input(destination);
        self.registers.write_fields(
            regs::RNG_CONFIG,
            regs::RNG_CONFIG_SRC.value(RngSource::Entropy) | regs::RNG_CONFIG_MODE.value(mode),
        );
    }

    fn initialize_random(&self) {
        self.registers.write_fields(
            regs::RNG_SRC_CONFIG,
            regs::RNG_SRC_CONFIG_RO_ENTROPY_SOURCE.value(Switch::Enable)
                | regs::RNG_SRC_CONFIG_RO_ENTROPY_SOURCE_LOCK.value(Switch::Enable),
        );
        self.registers
            .write(regs::RNG_RESEED_INTERVAL, RESEED_INTERVAL);

        // The first output seeds the generator, so nobody uses it.
        self.configure_rng(Destination::Memory, RngMode::ForceInstantiation);
        self.registers.write(regs::CRYPTO_LAST_BLOCK, 0);
        let mut unused: Aligned<AesBlock> = Aligned([0; AES_BLOCK_SIZE]);
        self.execute(Operation::Start, Buffers::Output(&mut unused.0));
    }

    fn generate_srk(&self) {
        self.configure_rng(Destination::Srk, RngMode::ForceReseed);
        self.registers.write(regs::CRYPTO_LAST_BLOCK, 0);
        self.execute(Operation::Start, Buffers::None);
    }
}

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> SecurityEngine<R, M> {
    /// Seeds the random number generators.
    #[doc(alias = "InitializeRandom")]
    pub fn initialize_random(&mut self) {
        for engine in self.engines() {
            engine.initialize_random();
        }
    }

    #[doc(alias = "GenerateRandomBytes")]
    pub fn random_bytes(&mut self, output: &mut [u8]) {
        if output.is_empty() {
            return;
        }
        let engine = self.engine();
        engine.configure_rng(Destination::Memory, RngMode::Normal);
        let aligned = output.len() - output.len() % AES_BLOCK_SIZE;
        let (blocks, rest) = output.split_at_mut(aligned);
        if aligned > 0 {
            let last = (aligned / AES_BLOCK_SIZE) as u32 - 1;
            engine.registers.write(regs::CRYPTO_LAST_BLOCK, last);
            engine.execute(Operation::Start, Buffers::Output(blocks));
        }
        if !rest.is_empty() {
            engine.execute_single_block(rest, &[]);
        }
    }

    pub fn random_u32(&mut self) -> u32 {
        let mut bytes = [0; 4];
        self.random_bytes(&mut bytes);
        u32::from_le_bytes(bytes)
    }

    /// Fills a slot with a random key of 256 bits.
    #[doc(alias = "SetRandomKey")]
    pub fn set_random_key(&mut self, slot: AesKeySlot) {
        let engine = self.engine();
        engine.configure_rng(Destination::KeyTable, RngMode::Normal);
        engine.registers.write(regs::CRYPTO_LAST_BLOCK, 0);
        for part in [WordQuad::Keys0To3, WordQuad::Keys4To7] {
            engine.registers.write_fields(
                regs::CRYPTO_KEYTABLE_DST,
                regs::CRYPTO_KEYTABLE_DST_KEY_INDEX.value(slot.index() as u32)
                    | regs::CRYPTO_KEYTABLE_DST_WORD_QUAD.value(part),
            );
            engine.execute(Operation::Start, Buffers::None);
        }
    }

    /// Creates the random keys that protect the context while the console
    /// sleeps.
    #[doc(alias = "GenerateSrk")]
    pub fn generate_srk(&mut self) {
        for engine in self.engines() {
            engine.generate_srk();
        }
    }
}
