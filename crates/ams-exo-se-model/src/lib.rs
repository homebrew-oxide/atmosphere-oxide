// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Software model of the security engine for host tests.
//!
//! The model does what the engine does when a driver writes to its registers.
//! It has the key table with its locks, AES, SHA-256, RSA, random numbers and
//! the context save. Locked keys ignore writes, and an operation with a locked
//! key ends with an error.
//!
//! Random numbers are the same in each run.

#![deny(unsafe_code)]

mod memory;

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use ams_crypto::bignum::Modulus;
use ams_crypto::{Aes128, Aes192, Aes256, BlockCipher, sha256};
use ams_exo_mock::{Block, Bus};
use ams_exo_se::registers::{
    self as regs, ContextSource, Core, DecryptAlgorithm, Destination, EncryptAlgorithm,
    InputSelect, IvSelect, KeyIvSelect, Operation, RsaKeyPart, SecurityEngineBlock, VectorSelect,
    WordQuad, XorPosition,
};
use ams_exo_se::{AES_KEY_SLOT_COUNT, AesBlock, KeySlotLock, RSA_KEY_SLOT_COUNT, RSA_SIZE};
use ams_reg::Registers;

pub use memory::ModelMemory;

/// What an AES key slot has in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AesSlot {
    pub key: [u8; 32],
    pub original_iv: AesBlock,
    pub updated_iv: AesBlock,
}

impl AesSlot {
    fn quad(&mut self, quad: WordQuad) -> &mut [u8] {
        match quad {
            WordQuad::Keys0To3 => &mut self.key[..16],
            WordQuad::Keys4To7 => &mut self.key[16..],
            WordQuad::OriginalIv => &mut self.original_iv,
            WordQuad::UpdatedIv => &mut self.updated_iv,
        }
    }
}

struct RsaSlot {
    exponent: [u32; RSA_SIZE / 4],
    modulus: [u32; RSA_SIZE / 4],
}

struct State {
    aes: [AesSlot; AES_KEY_SLOT_COUNT],
    rsa: [RsaSlot; RSA_KEY_SLOT_COUNT],
    srk: AesBlock,
    context_iv: AesBlock,
    saved_srk: Option<AesBlock>,
    random_count: u64,
}

impl State {
    fn random_block(&mut self) -> AesBlock {
        self.random_count += 1;
        let hash = sha256(&self.random_count.to_le_bytes());
        *hash.first_chunk().unwrap()
    }
}

/// An operation that the hardware would refuse.
struct Refused;

/// A security engine. Clones share the state.
#[derive(Clone)]
pub struct SecurityEngineModel {
    registers: Block<SecurityEngineBlock>,
    memory: ModelMemory,
    state: Rc<RefCell<State>>,
    context_block_count: u32,
}

impl fmt::Debug for SecurityEngineModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecurityEngineModel({:?})", self.registers)
    }
}

impl SecurityEngineModel {
    /// Creates the first engine, with zeros in all key slots.
    pub fn new(bus: &Bus, name: &'static str, memory: &ModelMemory) -> Self {
        Self::with_context_size(bus, name, memory, 133)
    }

    /// Creates the second engine of Mariko.
    pub fn new_second(bus: &Bus, name: &'static str, memory: &ModelMemory) -> Self {
        Self::with_context_size(bus, name, memory, 646)
    }

    fn with_context_size(
        bus: &Bus,
        name: &'static str,
        memory: &ModelMemory,
        context_block_count: u32,
    ) -> Self {
        let empty_rsa_slot = || RsaSlot {
            exponent: [0; RSA_SIZE / 4],
            modulus: [0; RSA_SIZE / 4],
        };
        let model = Self {
            registers: bus.block(name),
            memory: memory.clone(),
            state: Rc::new(RefCell::new(State {
                aes: Default::default(),
                rsa: std::array::from_fn(|_| empty_rsa_slot()),
                srk: [0; 16],
                context_iv: [0; 16],
                saved_srk: None,
                random_count: 0,
            })),
            context_block_count,
        };
        model.connect();
        model
    }

    /// Returns the registers for a driver.
    pub fn registers(&self) -> Block<SecurityEngineBlock> {
        self.registers.clone()
    }

    pub fn aes_slot(&self, slot: usize) -> AesSlot {
        self.state.borrow().aes[slot]
    }

    /// Puts a key into a slot, as the boot ROM and the fuses do.
    pub fn set_aes_key(&self, slot: usize, key: &[u8]) {
        self.state.borrow_mut().aes[slot].key[..key.len()].copy_from_slice(key);
    }

    /// Returns true if a slot has a lock.
    pub fn is_aes_slot_locked(&self, slot: usize, lock: KeySlotLock) -> bool {
        !self.aes_access(slot).contains(lock)
    }

    /// Returns the exponent and the modulus, with the lowest word first.
    pub fn rsa_slot(&self, slot: usize) -> ([u32; RSA_SIZE / 4], [u32; RSA_SIZE / 4]) {
        let slot = &self.state.borrow().rsa[slot];
        (slot.exponent, slot.modulus)
    }

    /// Returns the key of the last context save, which the engine stores in the
    /// power management controller.
    pub fn saved_context_key(&self) -> Option<AesBlock> {
        self.state.borrow().saved_srk
    }

    fn connect(&self) {
        let registers = &self.registers;
        let all_access = KeySlotLock::ACCESS.bits();
        for slot in 0..AES_KEY_SLOT_COUNT {
            let register = regs::CRYPTO_KEYTABLE_ACCESS.add(slot * 4);
            registers.preset(register, all_access);
            let block = registers.clone();
            registers.on_write(register, move |value| {
                // Access does not come back, and neither does the lock in the
                // other direction go away.
                let old = block.peek(register);
                let lock = KeySlotLock::DST_KEY_TABLE_ONLY.bits();
                old & value & all_access | (old | value) & lock
            });
        }
        registers.preset(regs::CRYPTO_SECURITY_PERKEY, 0xFFFF);
        registers.preset(regs::RSA_SECURITY_PERKEY, 0x3);
        for slot in 0..RSA_KEY_SLOT_COUNT {
            registers.preset(regs::RSA_KEYTABLE_ACCESS.add(slot * 4), 0x7);
        }
        for register in [
            regs::CRYPTO_SECURITY_PERKEY,
            regs::RSA_SECURITY_PERKEY,
            regs::RSA_KEYTABLE_ACCESS,
            regs::RSA_KEYTABLE_ACCESS.add(4),
        ] {
            let block = registers.clone();
            registers.on_write(register, move |value| block.peek(register) & value);
        }
        for register in [regs::INT_STATUS, regs::ERR_STATUS] {
            let block = registers.clone();
            registers.on_write(register, move |value| block.peek(register) & !value);
        }

        let model = self.clone();
        registers.on_write(regs::CRYPTO_KEYTABLE_DATA, move |value| {
            model.write_key_table(value);
            0
        });
        let model = self.clone();
        registers.on_write(regs::RSA_KEYTABLE_DATA, move |value| {
            model.write_rsa_key_table(value);
            0
        });
        let model = self.clone();
        registers.on_write(regs::OPERATION, move |value| {
            model.run(value);
            0
        });
        registers.on_write(regs::TZRAM_OPERATION, |_| 0);
    }

    fn aes_access(&self, slot: usize) -> KeySlotLock {
        let access = self
            .registers
            .peek(regs::CRYPTO_KEYTABLE_ACCESS.add(slot * 4));
        KeySlotLock::from_bits_truncate(access)
    }

    fn write_key_table(&self, value: u32) {
        let address = self.registers.read(regs::CRYPTO_KEYTABLE_ADDR);
        let slot = regs::CRYPTO_KEYTABLE_ADDR_KEYIV_KEY_SLOT.get(address) as usize;
        let (quad, needed) = match (
            regs::CRYPTO_KEYTABLE_ADDR_KEYIV_KEYIV_SEL.get(address),
            regs::CRYPTO_KEYTABLE_ADDR_KEYIV_IV_SEL.get(address),
        ) {
            (KeyIvSelect::Key, IvSelect::Original) => (WordQuad::Keys0To3, KeySlotLock::KEY_WRITE),
            (KeyIvSelect::Key, IvSelect::Updated) => (WordQuad::Keys4To7, KeySlotLock::KEY_WRITE),
            (KeyIvSelect::Iv, IvSelect::Original) => {
                (WordQuad::OriginalIv, KeySlotLock::ORIGINAL_IV_WRITE)
            }
            (KeyIvSelect::Iv, IvSelect::Updated) => {
                (WordQuad::UpdatedIv, KeySlotLock::UPDATED_IV_WRITE)
            }
        };
        if self.aes_access(slot).contains(needed) {
            let word = regs::CRYPTO_KEYTABLE_ADDR_KEYIV_IV_WORD.get(address) as usize;
            let mut state = self.state.borrow_mut();
            state.aes[slot].quad(quad)[word * 4..][..4].copy_from_slice(&value.to_le_bytes());
        }
    }

    fn write_rsa_key_table(&self, value: u32) {
        let address = self.registers.read(regs::RSA_KEYTABLE_ADDR);
        let slot = regs::RSA_KEYTABLE_ADDR_KEY_SLOT.get(address) as usize;
        let word = regs::RSA_KEYTABLE_ADDR_WORD_ADDR.get(address) as usize;
        let access = self.registers.peek(regs::RSA_KEYTABLE_ACCESS.add(slot * 4));
        if access & 2 != 0 {
            let slot = &mut self.state.borrow_mut().rsa[slot];
            match regs::RSA_KEYTABLE_ADDR_EXPMOD_SEL.get(address) {
                RsaKeyPart::Exponent => slot.exponent[word] = value,
                RsaKeyPart::Modulus => slot.modulus[word] = value,
            }
        }
    }

    /// Reads a linked list and returns the buffers in it.
    fn list(&self, address: u32) -> Vec<(u32, usize)> {
        let word = |offset: u32| {
            let bytes = self.memory.read(address + offset, 4);
            u32::from_le_bytes(bytes.try_into().unwrap())
        };
        let entries = 0..=word(0);
        let entry = |index| (word(index * 12 + 4), word(index * 12 + 8) as usize);
        entries.map(entry).filter(|(_, size)| *size > 0).collect()
    }

    fn input(&self) -> Vec<u8> {
        let list = self.list(self.registers.read(regs::IN_LL_ADDR));
        let buffers = list
            .iter()
            .flat_map(|(address, size)| self.memory.read(*address, *size));
        buffers.collect()
    }

    fn output(&self, mut data: &[u8]) {
        for (address, size) in self.list(self.registers.read(regs::OUT_LL_ADDR)) {
            let (now, later) = data.split_at(size.min(data.len()));
            self.memory.write(address, now);
            data = later;
        }
        assert!(data.is_empty(), "output does not fit into the buffer");
    }

    fn set_hash_result(&self, words: impl IntoIterator<Item = u32>) {
        for (index, word) in words.into_iter().enumerate() {
            self.registers
                .preset(regs::HASH_RESULT.add(index * 4), word);
        }
    }

    fn run(&self, operation: u32) {
        let result = match regs::OPERATION_OP.get(operation) {
            Operation::Start => self.start(),
            Operation::CtxSave => {
                self.save_context();
                Ok(())
            }
            other => panic!("the model has no operation {other:?}"),
        };
        let mut status = regs::INT_STATUS_IN_DONE.value(true)
            | regs::INT_STATUS_OUT_DONE.value(true)
            | regs::INT_STATUS_SE_OP_DONE.value(true);
        if result.is_err() {
            status = status | regs::INT_STATUS_ERR_STAT.value(true);
            self.registers.preset(regs::ERR_STATUS, 1);
        }
        self.registers.preset(regs::INT_STATUS, status.apply_to(0));
    }

    fn start(&self) -> Result<(), Refused> {
        let config = self.registers.read(regs::CONFIG);
        match (
            regs::CONFIG_ENC_ALG.get(config),
            regs::CONFIG_DEC_ALG.get(config),
        ) {
            (EncryptAlgorithm::AesEnc, _) => {
                self.run_aes(Core::Encrypt, regs::CONFIG_ENC_MODE.get(config))
            }
            (EncryptAlgorithm::Nop, DecryptAlgorithm::AesDec) => {
                self.run_aes(Core::Decrypt, regs::CONFIG_DEC_MODE.get(config))
            }
            (EncryptAlgorithm::Rng, _) => {
                self.run_random();
                Ok(())
            }
            (EncryptAlgorithm::Sha, _) => {
                self.run_sha(regs::CONFIG_ENC_MODE.get(config));
                Ok(())
            }
            (EncryptAlgorithm::Rsa, _) => self.run_rsa(),
            other => panic!("the model has no algorithm {other:?}"),
        }
    }

    fn block_count(&self) -> usize {
        self.registers.read(regs::CRYPTO_LAST_BLOCK) as usize + 1
    }

    fn cipher(&self, slot: usize, mode: u32) -> Box<dyn BlockCipher> {
        let key = self.aes_slot(slot).key;
        match mode {
            regs::MODE_KEY128 => Box::new(Aes128::new(key.first_chunk().unwrap())),
            regs::MODE_KEY192 => Box::new(Aes192::new(key.first_chunk().unwrap())),
            regs::MODE_KEY256 => Box::new(Aes256::new(&key)),
            _ => panic!("invalid AES key size {mode}"),
        }
    }

    fn run_aes(&self, core: Core, mode: u32) -> Result<(), Refused> {
        let config = self.registers.read(regs::CRYPTO_CONFIG);
        assert!(regs::CRYPTO_CONFIG_CORE_SEL.get(config) == core);
        let slot = regs::CRYPTO_CONFIG_KEY_INDEX.get(config) as usize;
        let destination = self.registers.get(regs::CONFIG, regs::CONFIG_DST);

        let access = self.aes_access(slot);
        let is_restricted = access.contains(KeySlotLock::DST_KEY_TABLE_ONLY);
        if !access.contains(KeySlotLock::KEY_USE)
            || is_restricted && destination != Destination::KeyTable
        {
            return Err(Refused);
        }

        let vector_source = regs::CRYPTO_CONFIG_VCTRAM_SEL.get(config);
        let input_source = regs::CRYPTO_CONFIG_INPUT_SEL.get(config);
        let xor_position = regs::CRYPTO_CONFIG_XOR_POS.get(config);
        let counter_step = regs::CRYPTO_CONFIG_CTR_CNTN.get(config);
        let cipher = self.cipher(slot, mode);
        let memory = self.input();
        let (memory, rest) = memory.as_chunks::<16>();
        assert!(rest.is_empty() && memory.len() == self.block_count());

        let counter_register = |index| regs::CRYPTO_LINEAR_CTR.add(index * 4);
        let mut counter = [0; 16];
        for (index, bytes) in counter.as_chunks_mut().0.iter_mut().enumerate() {
            *bytes = self.registers.peek(counter_register(index)).to_le_bytes();
        }
        let ivs = self.aes_slot(slot);
        let mut chain = match regs::CRYPTO_CONFIG_IV_SELECT.get(config) {
            IvSelect::Original => ivs.original_iv,
            IvSelect::Updated => ivs.updated_iv,
        };

        let mut output = Vec::new();
        for memory in memory {
            let mut block = match input_source {
                InputSelect::Memory => *memory,
                InputSelect::LinearCtr => counter,
                other => panic!("the model has no input {other:?}"),
            };
            let vector = match vector_source {
                VectorSelect::Memory => *memory,
                VectorSelect::InitAesout | VectorSelect::InitPrevMemory => chain,
                VectorSelect::Reserved => panic!("invalid vector"),
            };
            let xor = |block: &mut AesBlock| {
                block.iter_mut().zip(vector).for_each(|(a, b)| *a ^= b);
            };
            if xor_position == XorPosition::Top {
                xor(&mut block);
            }
            match core {
                Core::Encrypt => cipher.encrypt_block(&mut block),
                Core::Decrypt => cipher.decrypt_block(&mut block),
            }
            if xor_position == XorPosition::Bottom {
                xor(&mut block);
            }
            chain = match vector_source {
                VectorSelect::InitPrevMemory => *memory,
                _ => block,
            };
            let next = u128::from_be_bytes(counter).wrapping_add(counter_step.into());
            counter = next.to_be_bytes();
            output.push(block);
        }

        self.state.borrow_mut().aes[slot].updated_iv = chain;
        for (index, bytes) in counter.as_chunks().0.iter().enumerate() {
            let word = u32::from_le_bytes(*bytes);
            self.registers.preset(counter_register(index), word);
        }
        self.store_aes_result(destination, &output);
        Ok(())
    }

    fn store_aes_result(&self, destination: Destination, output: &[AesBlock]) {
        let last = output.last().expect("no output");
        match destination {
            Destination::Memory => self.output(output.as_flattened()),
            Destination::HashReg => {
                let words = last.as_chunks().0.iter();
                self.set_hash_result(words.map(|word| u32::from_le_bytes(*word)));
            }
            Destination::KeyTable => {
                let target = self.registers.read(regs::CRYPTO_KEYTABLE_DST);
                let slot = regs::CRYPTO_KEYTABLE_DST_KEY_INDEX.get(target) as usize;
                if self.aes_access(slot).contains(KeySlotLock::KEY_WRITE) {
                    let quad = regs::CRYPTO_KEYTABLE_DST_WORD_QUAD.get(target);
                    let mut state = self.state.borrow_mut();
                    state.aes[slot].quad(quad).copy_from_slice(last);
                }
            }
            Destination::Srk => {
                let mut state = self.state.borrow_mut();
                state.srk = *last;
                state.context_iv = [0; 16];
            }
            other => panic!("the model has no destination {other:?}"),
        }
    }

    fn run_random(&self) {
        let config = self.registers.read(regs::CRYPTO_CONFIG);
        assert!(regs::CRYPTO_CONFIG_INPUT_SEL.get(config) == InputSelect::Random);
        let destination = self.registers.get(regs::CONFIG, regs::CONFIG_DST);
        let blocks = (0..self.block_count()).map(|_| self.state.borrow_mut().random_block());
        let blocks: Vec<_> = blocks.collect();
        self.store_aes_result(destination, &blocks);
    }

    fn run_sha(&self, mode: u32) {
        assert!(mode == regs::MODE_SHA256, "the model has only SHA-256");
        let input = self.input();
        for register in [regs::SHA_MSG_LENGTH, regs::SHA_MSG_LEFT] {
            let size = self.registers.read(register);
            assert!(size as usize == input.len() * 8, "wrong message size");
        }
        let hash = sha256(&input);
        let words = hash.as_chunks().0.iter();
        self.set_hash_result(words.map(|word| u32::from_be_bytes(*word)));
    }

    fn run_rsa(&self) -> Result<(), Refused> {
        let slot = self
            .registers
            .get(regs::RSA_CONFIG, regs::RSA_CONFIG_KEY_SLOT) as usize;
        if self.registers.peek(regs::RSA_KEYTABLE_ACCESS.add(slot * 4)) & 4 == 0 {
            return Err(Refused);
        }
        let (exponent, modulus) = self.rsa_slot(slot);
        let exponent_size = self.registers.read(regs::RSA_EXP_SIZE) as usize;
        let modulus_size = (self.registers.read(regs::RSA_KEY_SIZE) as usize + 1) * 16;
        assert!(modulus[modulus_size..].iter().all(|word| *word == 0));

        let mut base = [0; RSA_SIZE / 4];
        for (word, bytes) in base.iter_mut().zip(self.input().as_chunks().0) {
            *word = u32::from_le_bytes(*bytes);
        }
        let modulus = Modulus::<{ RSA_SIZE / 4 }>::new(&modulus).ok_or(Refused)?;
        let result = modulus.pow(&base, &exponent[..exponent_size]);
        for (index, word) in result.into_iter().enumerate() {
            self.registers.preset(regs::RSA_OUTPUT.add(index * 4), word);
        }
        Ok(())
    }

    fn save_context(&self) {
        let automatic = self.registers.read(regs::CTX_SAVE_AUTO);
        if regs::CTX_SAVE_AUTO_ENABLE.get(automatic) {
            let count = regs::CTX_SAVE_AUTO_CURR_CNT.value(self.context_block_count);
            self.registers
                .preset(regs::CTX_SAVE_AUTO, count.apply_to(automatic));
            return;
        }
        if self.registers.read(regs::CONFIG) == 0 {
            return;
        }
        let Some(mut block) = self.context_block() else {
            let mut state = self.state.borrow_mut();
            state.saved_srk = Some(state.srk);
            return;
        };
        let mut state = self.state.borrow_mut();
        for (byte, iv) in block.iter_mut().zip(state.context_iv) {
            *byte ^= iv;
        }
        Aes128::new(&state.srk).encrypt_block(&mut block);
        state.context_iv = block;
        drop(state);
        self.output(&block);
    }

    /// Returns the next block of the context, or nothing if the engine is to
    /// save its key.
    fn context_block(&self) -> Option<AesBlock> {
        let config = self.registers.read(regs::CTX_SAVE_CONFIG);
        let mut state = self.state.borrow_mut();
        let block = match regs::CTX_SAVE_CONFIG_SRC.get(config) {
            ContextSource::Srk => return None,
            ContextSource::Mem => self.input().try_into().expect("not one block"),
            ContextSource::StickyBits => {
                let quad = regs::CTX_SAVE_CONFIG_STICKY_WORD_QUAD.get(config);
                [0xF0 | quad as u8; 16]
            }
            ContextSource::AesKeytable => {
                let slot = regs::CTX_SAVE_CONFIG_AES_KEY_INDEX.get(config) as usize;
                let quad = regs::CTX_SAVE_CONFIG_AES_WORD_QUAD.get(config);
                let quad = state.aes[slot].quad(quad);
                (&*quad).try_into().unwrap()
            }
            ContextSource::RsaKeytable => {
                let index = regs::CTX_SAVE_CONFIG_RSA_KEY_INDEX.get(config) as usize;
                let slot = &state.rsa[index / 2];
                let words = match index % 2 {
                    0 => &slot.exponent,
                    _ => &slot.modulus,
                };
                let quad = regs::CTX_SAVE_CONFIG_RSA_WORD_QUAD.get(config) as usize;
                let mut block = [0; 16];
                for (bytes, word) in block.as_chunks_mut().0.iter_mut().zip(&words[quad * 4..]) {
                    *bytes = word.to_le_bytes();
                }
                block
            }
            other => panic!("the model has no context source {other:?}"),
        };
        Some(block)
    }
}
