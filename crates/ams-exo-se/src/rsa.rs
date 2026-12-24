// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::iter;

use ams_exo_soc::DmaMemory;
use ams_reg::Registers;
use ams_tegra::Switch;

use crate::execute::{Buffers, Engine};
use crate::registers::{
    self as regs, DecryptAlgorithm, Destination, EncryptAlgorithm, Operation, RsaInputMode,
    RsaKeyPart, SecurityEngineBlock,
};
use crate::{KeySlotLock, SecurityEngine};

#[doc(alias = "RsaKeySlotCount")]
pub const RSA_KEY_SLOT_COUNT: usize = 2;
#[doc(alias = "RsaSize")]
pub const RSA_SIZE: usize = 0x100;

/// One of the slots for RSA keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RsaKeySlot(u8);

impl RsaKeySlot {
    /// # Panics
    ///
    /// Panics if there is no such slot.
    pub const fn new(index: u32) -> Self {
        assert!(index < RSA_KEY_SLOT_COUNT as u32, "no such RSA key slot");
        Self(index as u8)
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub fn all() -> impl Iterator<Item = Self> {
        (0..RSA_KEY_SLOT_COUNT as u8).map(Self)
    }
}

/// The sizes of a key in the units of the registers.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "RsaKeyInfo")]
pub(crate) struct RsaKeySizes {
    modulus: u32,
    exponent: u32,
}

impl RsaKeySizes {
    pub(crate) const EMPTY: Self = Self {
        modulus: 0,
        exponent: 0,
    };
}

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> Engine<'_, R, M> {
    /// Writes a number, starting with the lowest word.
    fn write_rsa_key(
        &self,
        slot: RsaKeySlot,
        part: RsaKeyPart,
        words: impl IntoIterator<Item = u32>,
    ) {
        for (index, word) in (0..).zip(words) {
            self.registers.write_fields(
                regs::RSA_KEYTABLE_ADDR,
                regs::RSA_KEYTABLE_ADDR_INPUT_MODE.value(RsaInputMode::Register)
                    | regs::RSA_KEYTABLE_ADDR_KEY_SLOT.value(slot.0.into())
                    | regs::RSA_KEYTABLE_ADDR_EXPMOD_SEL.value(part)
                    | regs::RSA_KEYTABLE_ADDR_WORD_ADDR.value(index),
            );
            self.registers.write(regs::RSA_KEYTABLE_DATA, word);
        }
    }

    fn configure_rsa(&self, slot: RsaKeySlot, sizes: RsaKeySizes) {
        self.registers.write_fields(
            regs::CONFIG,
            regs::CONFIG_ENC_ALG.value(EncryptAlgorithm::Rsa)
                | regs::CONFIG_DEC_ALG.value(DecryptAlgorithm::Nop)
                | regs::CONFIG_DST.value(Destination::RsaReg),
        );
        self.registers.write_fields(
            regs::RSA_CONFIG,
            regs::RSA_CONFIG_KEY_SLOT.value(slot.0.into()),
        );
        self.registers.write(regs::RSA_KEY_SIZE, sizes.modulus);
        self.registers.write(regs::RSA_EXP_SIZE, sizes.exponent);
    }
}

fn big_endian_words(number: &[u8]) -> impl Iterator<Item = u32> {
    let words = number.as_chunks().0.iter().rev();
    words.map(|word| u32::from_be_bytes(*word))
}

/// Copies a number and puts its lowest byte first.
fn reverse<'a>(number: &[u8], work: &'a mut [u8; RSA_SIZE]) -> &'a [u8] {
    let reversed = &mut work[..number.len()];
    for (output, input) in reversed.iter_mut().zip(number.iter().rev()) {
        *output = *input;
    }
    reversed
}

/// Numbers have their highest byte first.
impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> SecurityEngine<R, M> {
    #[doc(alias = "ClearRsaKeySlot")]
    pub fn clear_rsa_key_slot(&mut self, slot: RsaKeySlot) {
        self.rsa_key_sizes[slot.index()] = RsaKeySizes::EMPTY;
        for part in [RsaKeyPart::Modulus, RsaKeyPart::Exponent] {
            self.engine()
                .write_rsa_key(slot, part, iter::repeat_n(0, RSA_SIZE / 4));
        }
    }

    /// Blocks uses of a key until the next reset. Only the flags for keys have
    /// an effect.
    #[doc(alias = "LockRsaKeySlot")]
    pub fn lock_rsa_key_slot(&mut self, slot: RsaKeySlot, lock: KeySlotLock) {
        let access = |flag| match lock.contains(flag) {
            true => Switch::Disable,
            false => Switch::Enable,
        };
        if !(lock & !KeySlotLock::PER_KEY).is_empty() {
            self.registers().write_fields(
                regs::RSA_KEYTABLE_ACCESS.add(slot.index() * 4),
                regs::RSA_KEYTABLE_ACCESS_KEYREAD.value(access(KeySlotLock::KEY_READ))
                    | regs::RSA_KEYTABLE_ACCESS_KEYUPDATE.value(access(KeySlotLock::KEY_WRITE))
                    | regs::RSA_KEYTABLE_ACCESS_KEYUSE.value(access(KeySlotLock::KEY_USE)),
            );
        }
        if lock.contains(KeySlotLock::PER_KEY) {
            self.registers()
                .clear_bits(regs::RSA_SECURITY_PERKEY, 1 << slot.0);
        }
    }

    /// # Panics
    ///
    /// Panics if the modulus or the exponent is longer than 256 bytes, or if
    /// the modulus is shorter than 64 bytes.
    #[doc(alias = "SetRsaKey")]
    pub fn set_rsa_key(&mut self, slot: RsaKeySlot, modulus: &[u8], exponent: &[u8]) {
        assert!((64..=RSA_SIZE).contains(&modulus.len()) && exponent.len() <= RSA_SIZE);
        self.rsa_key_sizes[slot.index()] = RsaKeySizes {
            modulus: (modulus.len() / 64) as u32 - 1,
            exponent: (exponent.len() / 4) as u32,
        };
        let engine = self.engine();
        engine.write_rsa_key(slot, RsaKeyPart::Modulus, big_endian_words(modulus));
        engine.write_rsa_key(slot, RsaKeyPart::Exponent, big_endian_words(exponent));
    }

    /// The result takes the place of the base.
    ///
    /// # Panics
    ///
    /// Panics if the number is longer than 256 bytes.
    // The stack of the caller is small, so the copy must not live longer than this.
    #[doc(alias = "ModularExponentiate")]
    #[inline(never)]
    pub fn modular_exponentiate(&mut self, slot: RsaKeySlot, number: &mut [u8]) {
        let mut work = [0; RSA_SIZE];
        let input = reverse(number, &mut work);
        let engine = self.engine();
        engine.configure_rsa(slot, self.rsa_key_sizes[slot.index()]);
        engine.execute(Operation::Start, Buffers::Input(input));
        ams_crypto::clear(&mut work);
        self.rsa_result(number);
    }

    /// Starts an operation. The engine raises an interrupt when it is done, and
    /// [`SecurityEngine::rsa_result`] returns the result.
    #[doc(alias = "ModularExponentiateAsync")]
    pub fn start_modular_exponentiate(&mut self, slot: RsaKeySlot, base: &[u8]) {
        let mut work = [0; RSA_SIZE];
        let input = reverse(base, &mut work);
        self.engine()
            .configure_rsa(slot, self.rsa_key_sizes[slot.index()]);
        self.enable_interrupt();
        self.engine().start_and_read_input(input);
        ams_crypto::clear(&mut work);
    }

    /// # Panics
    ///
    /// Panics if the output is longer than 256 bytes.
    #[doc(alias = "GetRsaResult")]
    pub fn rsa_result(&self, output: &mut [u8]) {
        assert!(output.len() <= RSA_SIZE);
        let words = output.as_chunks_mut().0.iter_mut().rev();
        for (index, bytes) in words.enumerate() {
            let word: u32 = self.registers().read(regs::RSA_OUTPUT.add(index * 4));
            *bytes = word.to_be_bytes();
        }
    }
}
