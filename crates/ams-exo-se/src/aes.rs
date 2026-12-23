// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_soc::DmaMemory;
use ams_reg::{FieldSet, Registers};

use crate::execute::{Aligned, Buffers, DeviceList, Engine};
use crate::registers::{
    self as regs, Core, DecryptAlgorithm, Destination, EncryptAlgorithm, InputSelect, IvSelect,
    KeyIvSelect, MemoryInterface, Operation, SecurityEngineBlock, VectorSelect, WordQuad,
    XorPosition,
};
use crate::{KeySlotLock, SecurityEngine};

#[doc(alias = "AesBlockSize")]
pub const AES_BLOCK_SIZE: usize = 16;
pub type AesBlock = [u8; AES_BLOCK_SIZE];

#[doc(alias = "AesKeySlotCount")]
pub const AES_KEY_SLOT_COUNT: usize = 16;

/// One of the slots for AES keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AesKeySlot(u8);

impl AesKeySlot {
    /// # Panics
    ///
    /// Panics if there is no such slot.
    pub const fn new(index: u32) -> Self {
        assert!(index < AES_KEY_SLOT_COUNT as u32, "no such AES key slot");
        Self(index as u8)
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub fn all() -> impl Iterator<Item = Self> {
        (0..AES_KEY_SLOT_COUNT as u8).map(Self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "AesMode")]
pub enum KeySize {
    Bits128,
    Bits256,
}

impl KeySize {
    const fn mode(self) -> u32 {
        match self {
            Self::Bits128 => regs::MODE_KEY128,
            Self::Bits256 => regs::MODE_KEY256,
        }
    }
}

/// The data of an operation that can also work in place.
#[derive(Debug)]
pub enum Output<'a> {
    /// The input is in the same buffer.
    InPlace(&'a mut [u8]),
    To {
        output: &'a mut [u8],
        input: &'a [u8],
    },
}

impl<'a> Output<'a> {
    fn input(&self) -> &[u8] {
        match self {
            Self::InPlace(data) => data,
            Self::To { input, .. } => input,
        }
    }

    fn buffers(self) -> Buffers<'a> {
        match self {
            Self::InPlace(data) => Buffers::InPlace(data),
            Self::To { output, input } => Buffers::Copy(output, input),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Encrypt,
    Decrypt,
}

/// How the engine chains blocks.
#[derive(Clone, Copy)]
enum Chaining {
    Ecb,
    Ctr,
    Cmac,
    CbcEncrypt,
    CbcDecrypt,
}

impl Chaining {
    fn config(self) -> FieldSet<SecurityEngineBlock> {
        let (counter_step, vector, input, xor, hash) = match self {
            Self::Ecb => (
                0,
                VectorSelect::Memory,
                InputSelect::Memory,
                XorPosition::Bypass,
                false,
            ),
            Self::Ctr => (
                1,
                VectorSelect::Memory,
                InputSelect::LinearCtr,
                XorPosition::Bottom,
                false,
            ),
            Self::Cmac => (
                0,
                VectorSelect::InitAesout,
                InputSelect::Memory,
                XorPosition::Top,
                true,
            ),
            Self::CbcEncrypt => (
                0,
                VectorSelect::InitAesout,
                InputSelect::Memory,
                XorPosition::Top,
                false,
            ),
            Self::CbcDecrypt => (
                0,
                VectorSelect::InitPrevMemory,
                InputSelect::Memory,
                XorPosition::Bottom,
                false,
            ),
        };
        regs::CRYPTO_CONFIG_CTR_CNTN.value(counter_step)
            | regs::CRYPTO_CONFIG_IV_SELECT.value(IvSelect::Original)
            | regs::CRYPTO_CONFIG_VCTRAM_SEL.value(vector)
            | regs::CRYPTO_CONFIG_INPUT_SEL.value(input)
            | regs::CRYPTO_CONFIG_XOR_POS.value(xor)
            | regs::CRYPTO_CONFIG_HASH_ENB.raw_value(hash.into())
    }
}

/// Doubles a block in the field that CMAC uses, with the first byte as the
/// highest one.
#[doc(alias = "ExpandSubkey")]
fn double_big_endian(block: &mut AesBlock) {
    let value = u128::from_be_bytes(*block);
    *block = ((value << 1) ^ ((value >> 127) * 0x87)).to_be_bytes();
}

/// Doubles a block in the field that XTS uses, with the last byte as the
/// highest one.
#[doc(alias = "ExpandSubkeyLittleEndian")]
fn double_little_endian(block: &mut AesBlock) {
    let value = u128::from_le_bytes(*block);
    *block = ((value << 1) ^ ((value >> 127) * 0x87)).to_le_bytes();
}

#[doc(alias = "XorWithXtsTweak")]
fn xor_with_tweaks(data: &mut [AesBlock], mut tweak: AesBlock) {
    for block in data {
        for (byte, tweak) in block.iter_mut().zip(tweak) {
            *byte ^= tweak;
        }
        double_little_endian(&mut tweak);
    }
}

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> Engine<'_, R, M> {
    fn configure_aes(
        &self,
        slot: AesKeySlot,
        direction: Direction,
        size: KeySize,
        chaining: Chaining,
        destination: Destination,
    ) {
        let (encrypt, decrypt, core) = match direction {
            Direction::Encrypt => (
                EncryptAlgorithm::AesEnc,
                DecryptAlgorithm::Nop,
                Core::Encrypt,
            ),
            Direction::Decrypt => (
                EncryptAlgorithm::Nop,
                DecryptAlgorithm::AesDec,
                Core::Decrypt,
            ),
        };
        self.registers.write_fields(
            regs::CONFIG,
            regs::CONFIG_ENC_MODE.value(size.mode())
                | regs::CONFIG_DEC_MODE.value(size.mode())
                | regs::CONFIG_ENC_ALG.value(encrypt)
                | regs::CONFIG_DEC_ALG.value(decrypt)
                | regs::CONFIG_DST.value(destination),
        );
        self.registers.write_fields(
            regs::CRYPTO_CONFIG,
            chaining.config()
                | regs::CRYPTO_CONFIG_MEMIF.value(MemoryInterface::Ahb)
                | regs::CRYPTO_CONFIG_KEY_INDEX.value(slot.0.into())
                | regs::CRYPTO_CONFIG_CORE_SEL.value(core),
        );
    }

    fn set_block_count(&self, count: usize) {
        self.registers
            .write(regs::CRYPTO_LAST_BLOCK, count as u32 - 1);
    }

    fn write_key_table(&self, slot: AesKeySlot, word: FieldSet<SecurityEngineBlock>, value: u32) {
        self.registers.write_fields(
            regs::CRYPTO_KEYTABLE_ADDR,
            regs::CRYPTO_KEYTABLE_ADDR_KEYIV_KEY_SLOT.value(slot.0.into()) | word,
        );
        self.registers.write(regs::CRYPTO_KEYTABLE_DATA, value);
    }

    fn write_iv_word(&self, slot: AesKeySlot, select: IvSelect, index: u32, value: u32) {
        let word = regs::CRYPTO_KEYTABLE_ADDR_KEYIV_KEYIV_SEL.value(KeyIvSelect::Iv)
            | regs::CRYPTO_KEYTABLE_ADDR_KEYIV_IV_SEL.value(select)
            | regs::CRYPTO_KEYTABLE_ADDR_KEYIV_IV_WORD.value(index);
        self.write_key_table(slot, word, value);
    }

    #[doc(alias = "SetAesKeyIv")]
    fn set_iv(&self, slot: AesKeySlot, iv: &AesBlock) {
        for (index, word) in (0..).zip(iv.as_chunks().0) {
            self.write_iv_word(slot, IvSelect::Original, index, u32::from_le_bytes(*word));
        }
    }

    #[doc(alias = "SetCounter")]
    fn set_counter(&self, counter: &AesBlock) {
        for (index, word) in counter.as_chunks().0.iter().enumerate() {
            self.registers.write(
                regs::CRYPTO_LINEAR_CTR.add(index * 4),
                u32::from_le_bytes(*word),
            );
        }
    }

    fn clear_key(&self, slot: AesKeySlot) {
        for index in 0..16 {
            let word = regs::CRYPTO_KEYTABLE_ADDR_KEYIV_WORD.value(index);
            self.write_key_table(slot, word, 0);
        }
    }
}

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> SecurityEngine<R, M> {
    /// Clears a key and its IVs.
    #[doc(alias = "ClearAesKeySlot")]
    pub fn clear_aes_key_slot(&mut self, slot: AesKeySlot) {
        self.engine().clear_key(slot);
    }

    /// Clears a key and its IVs in the second engine.
    ///
    /// # Panics
    ///
    /// Panics on Erista, which has only one engine.
    #[doc(alias = "ClearAesKeySlot2")]
    pub fn clear_aes_key_slot2(&mut self, slot: AesKeySlot) {
        self.engine2().expect("no second engine").clear_key(slot);
    }

    #[doc(alias = "ClearAesKeyIv")]
    pub fn clear_aes_key_iv(&mut self, slot: AesKeySlot) {
        for index in 0..4 {
            self.engine()
                .write_iv_word(slot, IvSelect::Original, index, 0);
            self.engine()
                .write_iv_word(slot, IvSelect::Updated, index, 0);
        }
    }

    /// Blocks uses of a key until the next reset.
    #[doc(alias = "LockAesKeySlot")]
    pub fn lock_aes_key_slot(&mut self, slot: AesKeySlot, lock: KeySlotLock) {
        let access = lock & !KeySlotLock::PER_KEY;
        if !access.is_empty() {
            // A clear bit blocks access, except for the last one, which only
            // Mariko has.
            let mut allowed = !access & KeySlotLock::ACCESS;
            let mut mask = KeySlotLock::ACCESS;
            if self.is_mariko() {
                allowed |= access & KeySlotLock::DST_KEY_TABLE_ONLY;
                mask |= KeySlotLock::DST_KEY_TABLE_ONLY;
            }
            self.registers().modify(
                regs::CRYPTO_KEYTABLE_ACCESS.add(slot.index() * 4),
                FieldSet::new(mask.bits(), allowed.bits()),
            );
        }
        if lock.contains(KeySlotLock::PER_KEY) {
            self.registers()
                .clear_bits(regs::CRYPTO_SECURITY_PERKEY, 1 << slot.0);
        }
    }

    /// Writes a key to a slot.
    ///
    /// # Panics
    ///
    /// Panics if the key is longer than 32 bytes.
    #[doc(alias = "SetAesKey")]
    pub fn set_aes_key(&mut self, slot: AesKeySlot, key: &[u8]) {
        assert!(key.len() <= 32, "AES key is too long");
        for (index, word) in (0..).zip(key.as_chunks().0) {
            let field = regs::CRYPTO_KEYTABLE_ADDR_KEYIV_KEY_WORD.value(index);
            self.engine()
                .write_key_table(slot, field, u32::from_le_bytes(*word));
        }
    }

    /// Decrypts a key with the key in another slot, without showing it to
    /// software. `size` is the size of the other key.
    #[doc(alias = "SetEncryptedAesKey128")]
    #[doc(alias = "SetEncryptedAesKey256")]
    pub fn set_encrypted_aes_key(
        &mut self,
        destination: AesKeySlot,
        key_encryption_key: AesKeySlot,
        size: KeySize,
        key: &AesBlock,
    ) {
        let engine = self.engine();
        engine.configure_aes(
            key_encryption_key,
            Direction::Decrypt,
            size,
            Chaining::Ecb,
            Destination::KeyTable,
        );
        engine.set_block_count(1);
        engine.registers.write_fields(
            regs::CRYPTO_KEYTABLE_DST,
            regs::CRYPTO_KEYTABLE_DST_KEY_INDEX.value(destination.0.into())
                | regs::CRYPTO_KEYTABLE_DST_WORD_QUAD.value(WordQuad::Keys0To3),
        );
        engine.execute(Operation::Start, Buffers::Input(key));
    }

    #[doc(alias = "EncryptAes128")]
    #[doc(alias = "EncryptAes256")]
    pub fn encrypt_aes_block(
        &mut self,
        slot: AesKeySlot,
        size: KeySize,
        block: &AesBlock,
    ) -> AesBlock {
        self.crypt_block(slot, Direction::Encrypt, size, block)
    }

    #[doc(alias = "DecryptAes128")]
    pub fn decrypt_aes128_block(&mut self, slot: AesKeySlot, block: &AesBlock) -> AesBlock {
        self.crypt_block(slot, Direction::Decrypt, KeySize::Bits128, block)
    }

    fn crypt_block(
        &self,
        slot: AesKeySlot,
        direction: Direction,
        size: KeySize,
        block: &AesBlock,
    ) -> AesBlock {
        let engine = self.engine();
        engine.configure_aes(slot, direction, size, Chaining::Ecb, Destination::Memory);
        let mut output = [0; AES_BLOCK_SIZE];
        engine.execute_single_block(&mut output, block);
        output
    }

    /// Encrypts or decrypts data of any size.
    ///
    /// # Panics
    ///
    /// Panics if the output and the input have different sizes.
    #[doc(alias = "ComputeAes128Ctr")]
    pub fn aes128_ctr(&mut self, slot: AesKeySlot, data: Output<'_>, counter: &AesBlock) {
        let size = data.input().len();
        if size == 0 {
            return;
        }
        let engine = self.engine();
        // Nintendo writes this value, but nobody knows why.
        engine.registers.write(regs::SPARE, 1);
        engine.configure_aes(
            slot,
            Direction::Encrypt,
            KeySize::Bits128,
            Chaining::Ctr,
            Destination::Memory,
        );
        engine.set_counter(counter);

        let aligned = size - size % AES_BLOCK_SIZE;
        let (blocks, rest) = match data {
            Output::InPlace(data) => {
                let (blocks, rest) = data.split_at_mut(aligned);
                (Buffers::InPlace(blocks), Output::InPlace(rest))
            }
            Output::To { output, input } => {
                assert!(output.len() == input.len());
                let (output, output_rest) = output.split_at_mut(aligned);
                let (input, input_rest) = input.split_at(aligned);
                let rest = Output::To {
                    output: output_rest,
                    input: input_rest,
                };
                (Buffers::Copy(output, input), rest)
            }
        };
        if aligned > 0 {
            engine.set_block_count(aligned / AES_BLOCK_SIZE);
            engine.execute(Operation::Start, blocks);
        }
        if size > aligned {
            let mut block = [0; AES_BLOCK_SIZE];
            let block = &mut block[..size - aligned];
            engine.execute_single_block(block, rest.input());
            match rest {
                Output::InPlace(output) | Output::To { output, .. } => {
                    output.copy_from_slice(block);
                }
            }
        }
    }

    #[doc(alias = "ComputeAes128Cmac")]
    #[doc(alias = "ComputeAes256Cmac")]
    pub fn aes_cmac(&mut self, slot: AesKeySlot, size: KeySize, data: &[u8]) -> AesBlock {
        let last_start = data.len().saturating_sub(1) / AES_BLOCK_SIZE * AES_BLOCK_SIZE;
        let (first_blocks, last) = data.split_at(last_start);

        let mut subkey = self.encrypt_aes_block(slot, size, &[0; AES_BLOCK_SIZE]);
        double_big_endian(&mut subkey);
        let mut last_block: Aligned<AesBlock> = Aligned([0; AES_BLOCK_SIZE]);
        last_block.0[..last.len()].copy_from_slice(last);
        if last.len() < AES_BLOCK_SIZE {
            double_big_endian(&mut subkey);
            last_block.0[last.len()] = 0x80;
        }
        for (byte, subkey) in last_block.0.iter_mut().zip(subkey) {
            *byte ^= subkey;
        }

        let engine = self.engine();
        engine.configure_aes(
            slot,
            Direction::Encrypt,
            size,
            Chaining::Cmac,
            Destination::HashReg,
        );
        engine.set_iv(slot, &[0; AES_BLOCK_SIZE]);
        if !first_blocks.is_empty() {
            engine.set_block_count(first_blocks.len() / AES_BLOCK_SIZE);
            engine.execute(Operation::Start, Buffers::Input(first_blocks));
            engine.registers.modify(
                regs::CRYPTO_CONFIG,
                regs::CRYPTO_CONFIG_IV_SELECT.value(IvSelect::Updated),
            );
        }
        engine.set_block_count(1);
        engine.execute(Operation::Start, Buffers::Input(&last_block.0));

        let mut mac = [0; AES_BLOCK_SIZE];
        for (index, bytes) in mac.as_chunks_mut().0.iter_mut().enumerate() {
            let word: u32 = engine.registers.read(regs::HASH_RESULT.add(index * 4));
            *bytes = word.to_le_bytes();
        }
        mac
    }

    /// # Panics
    ///
    /// Panics if the data does not consist of whole blocks.
    #[doc(alias = "EncryptAes128Cbc")]
    #[doc(alias = "EncryptAes256Cbc")]
    pub fn encrypt_aes_cbc(
        &mut self,
        slot: AesKeySlot,
        size: KeySize,
        data: Output<'_>,
        iv: &AesBlock,
    ) {
        self.crypt_cbc(slot, Direction::Encrypt, size, data, iv);
    }

    /// # Panics
    ///
    /// Panics if the data does not consist of whole blocks.
    #[doc(alias = "DecryptAes128Cbc")]
    #[doc(alias = "DecryptAes256Cbc")]
    pub fn decrypt_aes_cbc(
        &mut self,
        slot: AesKeySlot,
        size: KeySize,
        data: Output<'_>,
        iv: &AesBlock,
    ) {
        self.crypt_cbc(slot, Direction::Decrypt, size, data, iv);
    }

    fn crypt_cbc(
        &self,
        slot: AesKeySlot,
        direction: Direction,
        size: KeySize,
        data: Output<'_>,
        iv: &AesBlock,
    ) {
        let data_size = data.input().len();
        if data_size == 0 {
            return;
        }
        assert!(data_size.is_multiple_of(AES_BLOCK_SIZE));
        let chaining = match direction {
            Direction::Encrypt => Chaining::CbcEncrypt,
            Direction::Decrypt => Chaining::CbcDecrypt,
        };
        let engine = self.engine();
        engine.configure_aes(slot, direction, size, chaining, Destination::Memory);
        engine.set_iv(slot, iv);
        engine.set_block_count(data_size / AES_BLOCK_SIZE);
        engine.execute(Operation::Start, data.buffers());
    }

    /// Decrypts a sector in place. The tweak has the sector number with the
    /// highest byte first, which is not standard.
    #[doc(alias = "DecryptAes128Xts")]
    pub fn decrypt_aes128_xts(
        &mut self,
        data_slot: AesKeySlot,
        tweak_slot: AesKeySlot,
        data: &mut [AesBlock],
        sector: u64,
    ) {
        if data.is_empty() {
            return;
        }
        let tweak = u128::from(sector).to_be_bytes();
        let tweak = self.encrypt_aes_block(tweak_slot, KeySize::Bits128, &tweak);
        xor_with_tweaks(data, tweak);
        let engine = self.engine();
        engine.configure_aes(
            data_slot,
            Direction::Decrypt,
            KeySize::Bits128,
            Chaining::Ecb,
            Destination::Memory,
        );
        engine.set_block_count(data.len());
        engine.execute(Operation::Start, Buffers::InPlace(data.as_flattened_mut()));
        xor_with_tweaks(data, tweak);
    }

    /// Starts to encrypt memory of the normal world. The engine raises an
    /// interrupt when it is done.
    #[doc(alias = "EncryptAes128CbcAsync")]
    pub fn start_encrypt_aes128_cbc(
        &mut self,
        slot: AesKeySlot,
        output: DeviceList,
        input: DeviceList,
        size: usize,
        iv: &AesBlock,
    ) {
        self.engine().set_iv(slot, iv);
        self.start_aes128(
            slot,
            Direction::Encrypt,
            Chaining::CbcEncrypt,
            output,
            input,
            size,
        );
    }

    /// Starts to decrypt memory of the normal world. The engine raises an
    /// interrupt when it is done.
    #[doc(alias = "DecryptAes128CbcAsync")]
    pub fn start_decrypt_aes128_cbc(
        &mut self,
        slot: AesKeySlot,
        output: DeviceList,
        input: DeviceList,
        size: usize,
        iv: &AesBlock,
    ) {
        self.engine().set_iv(slot, iv);
        self.start_aes128(
            slot,
            Direction::Decrypt,
            Chaining::CbcDecrypt,
            output,
            input,
            size,
        );
    }

    /// Starts to encrypt or decrypt memory of the normal world. The engine
    /// raises an interrupt when it is done.
    #[doc(alias = "ComputeAes128CtrAsync")]
    pub fn start_aes128_ctr(
        &mut self,
        slot: AesKeySlot,
        output: DeviceList,
        input: DeviceList,
        size: usize,
        counter: &AesBlock,
    ) {
        // Nintendo writes this value, but nobody knows why.
        self.registers().write(regs::SPARE, 1);
        self.engine().set_counter(counter);
        self.start_aes128(slot, Direction::Encrypt, Chaining::Ctr, output, input, size);
    }

    #[doc(alias = "ComputeAes128Async")]
    fn start_aes128(
        &mut self,
        slot: AesKeySlot,
        direction: Direction,
        chaining: Chaining,
        output: DeviceList,
        input: DeviceList,
        size: usize,
    ) {
        if size == 0 {
            return;
        }
        assert!(size >= AES_BLOCK_SIZE, "less than a block");
        let engine = self.engine();
        engine.configure_aes(
            slot,
            direction,
            KeySize::Bits128,
            chaining,
            Destination::Memory,
        );
        // The buffers of the normal world are in DRAM.
        engine.registers.modify(
            regs::CRYPTO_CONFIG,
            regs::CRYPTO_CONFIG_MEMIF.value(MemoryInterface::Mccif),
        );
        engine.set_block_count(size / AES_BLOCK_SIZE);
        self.enable_interrupt();
        self.engine().start_raw(output, input);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_blocks() {
        // The subkeys from RFC 4493.
        let mut block = 0x7DF76B0C_1AB899B3_3E42F047_B91B546Fu128.to_be_bytes();
        double_big_endian(&mut block);
        assert_eq!(
            u128::from_be_bytes(block),
            0xFBEED618_35713366_7C85E08F_7236A8DE
        );
        double_big_endian(&mut block);
        assert_eq!(
            u128::from_be_bytes(block),
            0xF7DDAC30_6AE266CC_F90BC11E_E46D513B
        );

        let mut block = (1u128 << 127 | 1).to_le_bytes();
        double_little_endian(&mut block);
        assert_eq!(u128::from_le_bytes(block), 0x87 ^ 2);
    }
}
