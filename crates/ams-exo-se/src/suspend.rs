// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_soc::DmaMemory;
use ams_reg::{FieldSet, Register, Registers};

use crate::SecurityEngine;
use crate::aes::{AES_BLOCK_SIZE, AES_KEY_SLOT_COUNT, AesBlock};
use crate::execute::{Aligned, Buffers, Engine};
use crate::registers::{
    self as regs, ContextSource, DecryptAlgorithm, Destination, EncryptAlgorithm, Operation,
    SecurityEngineBlock, TzramMode, WordQuad,
};
use crate::rsa::{RSA_KEY_SLOT_COUNT, RSA_SIZE};

/// The state of the first engine, encrypted with a random key.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Context {
    pub random: AesBlock,
    pub sticky_bits: [AesBlock; 2],
    pub aes_key: [[AesBlock; 2]; AES_KEY_SLOT_COUNT],
    pub aes_oiv: [AesBlock; AES_KEY_SLOT_COUNT],
    pub aes_uiv: [AesBlock; AES_KEY_SLOT_COUNT],
    pub rsa_key: [[[AesBlock; RSA_SIZE / AES_BLOCK_SIZE]; 2]; RSA_KEY_SLOT_COUNT],
    pub fixed_pattern: AesBlock,
}

const _: () = assert!(size_of::<Context>() == 0x840);

impl core::fmt::Debug for Context {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Context").finish_non_exhaustive()
    }
}

/// What the lock registers must have after a wake up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StickyBits {
    pub se_security: u8,
    pub tzram_security: u8,
    pub crypto_security_perkey: u16,
    pub crypto_keytable_access: [u8; AES_KEY_SLOT_COUNT],
    pub rsa_security_perkey: u8,
    pub rsa_keytable_access: [u8; RSA_KEY_SLOT_COUNT],
}

/// The boot ROM checks that this decrypts to the right value.
#[doc(alias = "FixedPattern")]
const FIXED_PATTERN: AesBlock = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// The number of blocks that the engines save on their own.
#[doc(alias = "SE1ContextSaveOperationCount")]
const CONTEXT_BLOCK_COUNT: u32 = 133;
#[doc(alias = "SE2ContextSaveOperationCount")]
const CONTEXT_BLOCK_COUNT2: u32 = 646;

const _: () = assert!((CONTEXT_BLOCK_COUNT as usize - 1) * AES_BLOCK_SIZE == size_of::<Context>());

fn source(source: ContextSource) -> FieldSet<SecurityEngineBlock> {
    regs::CTX_SAVE_CONFIG_SRC.value(source)
}

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> Engine<'_, R, M> {
    /// Encrypts a block of the context.
    #[doc(alias = "SaveContextBlock")]
    #[doc(alias = "ExecuteContextSaveOperation")]
    fn save_block(
        &self,
        config: FieldSet<SecurityEngineBlock>,
        input: Option<&AesBlock>,
    ) -> AesBlock {
        self.registers.write_fields(regs::CTX_SAVE_CONFIG, config);
        self.registers.write(regs::CRYPTO_LAST_BLOCK, 0);
        let mut output: Aligned<AesBlock> = Aligned([0; AES_BLOCK_SIZE]);
        let buffers = match input {
            Some(input) => Buffers::Copy(&mut output.0, input),
            None => Buffers::Output(&mut output.0),
        };
        self.execute(Operation::CtxSave, buffers);
        output.0
    }
}

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> SecurityEngine<R, M> {
    /// Returns true if the lock registers are as they were before the sleep.
    #[doc(alias = "ValidateStickyBits")]
    pub fn validate_sticky_bits(&self, expected: &StickyBits) -> bool {
        let is_equal = |register: Register<SecurityEngineBlock>, expected: u16| {
            self.registers().read(register) as u16 == expected
        };
        let aes = expected.crypto_keytable_access.iter().enumerate();
        let rsa = expected.rsa_keytable_access.iter().enumerate();
        is_equal(regs::SE_SECURITY, expected.se_security.into())
            && is_equal(regs::TZRAM_SECURITY, expected.tzram_security.into())
            && is_equal(
                regs::CRYPTO_SECURITY_PERKEY,
                expected.crypto_security_perkey,
            )
            && aes.into_iter().all(|(slot, access)| {
                is_equal(regs::CRYPTO_KEYTABLE_ACCESS.add(slot * 4), (*access).into())
            })
            && is_equal(
                regs::RSA_SECURITY_PERKEY,
                expected.rsa_security_perkey.into(),
            )
            && rsa.into_iter().all(|(slot, access)| {
                is_equal(regs::RSA_KEYTABLE_ACCESS.add(slot * 4), (*access).into())
            })
    }

    /// Encrypts all keys with a new random key and hands that key to the power
    /// management controller. This is for Erista.
    #[doc(alias = "SaveContext")]
    pub fn save_context(&mut self, context: &mut Context) {
        self.generate_srk();

        let mut random: Aligned<AesBlock> = Aligned([0; AES_BLOCK_SIZE]);
        self.random_bytes(&mut random.0);
        let engine = self.engine();
        engine.registers.write_fields(
            regs::CONFIG,
            regs::CONFIG_ENC_ALG.value(EncryptAlgorithm::AesEnc)
                | regs::CONFIG_DEC_ALG.value(DecryptAlgorithm::Nop)
                | regs::CONFIG_DST.value(Destination::Memory),
        );
        context.random = engine.save_block(source(ContextSource::Mem), Some(&random.0));

        for (index, block) in (0..).zip(&mut context.sticky_bits) {
            let word_quad = regs::CTX_SAVE_CONFIG_STICKY_WORD_QUAD.value(index);
            *block = engine.save_block(source(ContextSource::StickyBits) | word_quad, None);
        }

        let aes = |slot: u32, part| {
            source(ContextSource::AesKeytable)
                | regs::CTX_SAVE_CONFIG_AES_KEY_INDEX.value(slot)
                | regs::CTX_SAVE_CONFIG_AES_WORD_QUAD.value(part)
        };
        for (slot, [low, high]) in (0..).zip(&mut context.aes_key) {
            *low = engine.save_block(aes(slot, WordQuad::Keys0To3), None);
            *high = engine.save_block(aes(slot, WordQuad::Keys4To7), None);
        }
        for (slot, iv) in (0..).zip(&mut context.aes_oiv) {
            *iv = engine.save_block(aes(slot, WordQuad::OriginalIv), None);
        }
        for (slot, iv) in (0..).zip(&mut context.aes_uiv) {
            *iv = engine.save_block(aes(slot, WordQuad::UpdatedIv), None);
        }

        for (slot, [modulus, exponent]) in (0..).zip(&mut context.rsa_key) {
            for (part, blocks) in [(1, modulus), (0, exponent)] {
                for (index, block) in (0..).zip(blocks) {
                    let config = source(ContextSource::RsaKeytable)
                        | regs::CTX_SAVE_CONFIG_RSA_KEY_INDEX.value(slot * 2 + part)
                        | regs::CTX_SAVE_CONFIG_RSA_WORD_QUAD.value(index);
                    *block = engine.save_block(config, None);
                }
            }
        }

        context.fixed_pattern = engine.save_block(source(ContextSource::Mem), Some(&FIXED_PATTERN));

        engine
            .registers
            .write_fields(regs::CTX_SAVE_CONFIG, source(ContextSource::Srk));
        engine.registers.write(regs::CRYPTO_LAST_BLOCK, 0);
        engine.execute(Operation::CtxSave, Buffers::None);

        // An empty operation ends the sequence.
        engine.registers.write(regs::CONFIG, 0);
        engine.execute(Operation::CtxSave, Buffers::None);
    }

    /// Lets the engines save their state on their own. Only Mariko can do so.
    #[doc(alias = "ConfigureAutomaticContextSave")]
    pub fn configure_automatic_context_save(&mut self) {
        if self.is_mariko() {
            for engine in self.engines() {
                engine.registers.write_fields(
                    regs::CTX_SAVE_AUTO,
                    regs::CTX_SAVE_AUTO_ENABLE.value(true) | regs::CTX_SAVE_AUTO_LOCK.value(true),
                );
            }
        }
    }

    /// Saves the state of both engines. This is for Mariko.
    ///
    /// # Panics
    ///
    /// Panics if an engine has an error or if the state was already saved.
    #[doc(alias = "SaveContextAutomatic")]
    pub fn save_context_automatic(&mut self) {
        let check_block_counts = |counts: [u32; 2]| {
            for (engine, expected) in self.engines().zip(counts) {
                let count = engine
                    .registers
                    .get(regs::CTX_SAVE_AUTO, regs::CTX_SAVE_AUTO_CURR_CNT);
                assert!(count == expected, "wrong number of context blocks");
            }
        };
        assert!(self.is_mariko(), "no automatic context save");

        self.validate_error_status();
        check_block_counts([0, 0]);
        for engine in self.engines() {
            engine.configure_random_input(Destination::Memory);
        }
        for engine in self.engines() {
            engine.registers.write_fields(
                regs::OPERATION,
                regs::OPERATION_OP.value(Operation::CtxSave),
            );
        }
        for engine in self.engines() {
            engine.wait_until_idle();
        }
        check_block_counts([CONTEXT_BLOCK_COUNT, CONTEXT_BLOCK_COUNT2]);
        self.validate_error_status();
    }

    /// Copies the secure memory to a place that keeps its content during the
    /// sleep. This is for Mariko.
    #[doc(alias = "SaveTzramAutomatic")]
    pub fn save_tzram_automatic(&mut self) {
        self.registers().write_fields(
            regs::TZRAM_OPERATION,
            regs::TZRAM_OPERATION_MODE.value(TzramMode::Save)
                | regs::TZRAM_OPERATION_REQ.value(true),
        );
        while self
            .registers()
            .get(regs::TZRAM_OPERATION, regs::TZRAM_OPERATION_BUSY)
        {}
    }
}
