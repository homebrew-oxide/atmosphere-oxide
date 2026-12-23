// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Exponentiations with keys from the normal world, and with private keys that
//! only the monitor has.

use ams_common::TargetFirmware;
use ams_crypto::constant_time_eq;
use ams_exo_boot::{key_generation, key_slots};
use ams_exo_se::{AesBlock, RSA_SIZE, Sha256Hash};
use ams_util::align::is_aligned_u64;

use super::aes::EsKeyType;
use super::operation::{Output, Step};
use super::{Arguments, CallError, ensure};
use crate::Monitor;
use crate::key_storage::ImportRsaKey;
use crate::platform::Platform;

/// The number that must survive a test of a key pair.
const TEST_MESSAGE: [u8; RSA_SIZE] = [b'D'; RSA_SIZE];

impl<P: Platform> Monitor<P> {
    fn start_exponentiation(&mut self, message: &[u8; RSA_SIZE], step: Step) {
        self.operation.step = step;
        self.devices
            .engine
            .start_modular_exponentiate(key_slots::RSA_TEMPORARY, message);
    }

    /// Reads numbers from one page of the normal world.
    fn read_numbers<const N: usize>(
        &mut self,
        numbers: &mut [[u8; RSA_SIZE]; N],
        addresses: [u64; N],
    ) -> Result<(), CallError> {
        let page = self.user_page(addresses[0])?;
        for (address, number) in addresses.into_iter().zip(numbers) {
            self.read_user(page, address, number)?;
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn modular_exponentiate(&mut self, arguments: &Arguments) -> Result<(), CallError> {
        let [
            _,
            message_address,
            exponent_address,
            modulus_address,
            exponent_size,
            ..,
        ] = arguments.0;
        let is_valid = is_aligned_u64(exponent_size, 4) && exponent_size <= RSA_SIZE as u64;
        ensure(is_valid, CallError::InvalidArgument)?;
        let mut numbers = [[0; RSA_SIZE]; 2];
        self.read_numbers(&mut numbers, [message_address, modulus_address])?;
        let [message, modulus] = &numbers;
        let mut exponent = [0; RSA_SIZE];
        let exponent = &mut exponent[..exponent_size as usize];
        let page = self.user_page(message_address)?;
        self.read_user(page, exponent_address, exponent)?;

        let engine = &mut self.devices.engine;
        engine.set_rsa_key(key_slots::RSA_TEMPORARY, modulus, exponent);
        self.operation.output = Output::Number;
        self.start_exponentiation(message, Step::Exponentiation);
        Ok(())
    }

    /// Uses a private key that an earlier call has imported. The first call
    /// after an import also tests if the modulus belongs to the key.
    #[inline(never)]
    pub(super) fn modular_exponentiate_by_storage_key(
        &mut self,
        arguments: &Arguments,
    ) -> Result<(), CallError> {
        let [_, message, modulus, option, ..] = arguments.0;
        let option = option as u32;
        let mode = match self.target_firmware() >= TargetFirmware::V5_0_0 {
            true => option & 0b11,
            false => 0,
        };
        // Nintendo ignores the bits 2 to 7.
        ensure(option >> 8 == 0, CallError::InvalidArgument)?;
        let key = match mode {
            0 => ImportRsaKey::Lotus,
            1 => ImportRsaKey::Ssl,
            2 => ImportRsaKey::EsClientCert,
            _ => return Err(CallError::InvalidArgument),
        };
        let mut numbers = [[0; RSA_SIZE]; 2];
        self.read_numbers(&mut numbers, [message, modulus])?;
        let [message, modulus] = &numbers;

        self.operation.output = Output::Number;
        if self.load_rsa_key(key_slots::RSA_TEMPORARY, key) {
            self.start_exponentiation(message, Step::Exponentiation);
        } else {
            self.operation.message = *message;
            self.import_rsa_modulus(key, modulus);
            self.load_provisional_rsa_public_key(key_slots::RSA_TEMPORARY, key);
            self.start_exponentiation(&TEST_MESSAGE, Step::TestPublicKey(key));
        }
        Ok(())
    }

    fn rsa_result(&self) -> [u8; RSA_SIZE] {
        let mut result = [0; RSA_SIZE];
        self.devices.engine.rsa_result(&mut result);
        result
    }

    #[doc(alias = "TestRsaPrivateKey")]
    #[inline(never)]
    pub(super) fn test_private_key(&mut self, key: ImportRsaKey) {
        let encrypted = self.rsa_result();
        self.load_provisional_rsa_key(key_slots::RSA_TEMPORARY, key);
        self.start_exponentiation(&encrypted, Step::TestPrivateKey(key));
    }

    /// Runs the operation that has waited for the test of its key.
    #[doc(alias = "VerifyTestRsaKeyResult")]
    #[inline(never)]
    pub(super) fn start_exponentiation_after_test(
        &mut self,
        key: ImportRsaKey,
    ) -> Result<(), CallError> {
        if constant_time_eq(&self.rsa_result(), &TEST_MESSAGE) {
            self.commit_rsa_modulus(key);
        }
        let is_loaded = self.load_rsa_key(key_slots::RSA_TEMPORARY, key);
        ensure(is_loaded, CallError::InvalidArgument)?;
        let message = self.operation.message;
        self.start_exponentiation(&message, Step::Exponentiation);
        Ok(())
    }

    /// Starts to decrypt a title key that is encrypted for this console.
    #[inline(never)]
    pub(super) fn prepare_es_device_unique_key(
        &mut self,
        arguments: &Arguments,
    ) -> Result<(), CallError> {
        let [_, message, modulus, .., option] = arguments.0;
        let label_digest = arguments.bytes(3);
        let option = option as u32;
        let generation = match self.target_firmware() >= TargetFirmware::V3_0_0 {
            true => (option as usize & 0x3F).saturating_sub(1),
            false => key_generation::V1_0_0,
        };
        ensure(option >> 8 == 0, CallError::InvalidArgument)?;
        self.ensure_known_generation(generation)?;
        let key_type =
            EsKeyType::from_bits(option >> 6 & 0b11).ok_or(CallError::InvalidArgument)?;

        let mut numbers = [[0; RSA_SIZE]];
        self.read_numbers(&mut numbers, [message])?;
        let page = self.user_page(message)?;
        ensure(
            page.contains(modulus, RSA_SIZE as u64),
            CallError::InvalidArgument,
        )?;
        let is_loaded = self.load_rsa_key(key_slots::RSA_TEMPORARY, ImportRsaKey::EsDrmCert);
        ensure(is_loaded, CallError::NotInitialized)?;
        self.operation.output = Output::EsKey {
            generation,
            key_type,
            label_digest,
        };
        self.start_exponentiation(&numbers[0], Step::Exponentiation);
        Ok(())
    }

    /// Returns an access key for the title key in the result of the engine.
    pub(super) fn unwrap_es_key(
        &mut self,
        buffer: &mut [u8; RSA_SIZE],
        generation: usize,
        key_type: EsKeyType,
        label_digest: &Sha256Hash,
    ) -> Result<AesBlock, CallError> {
        let mut key_source = [0; 16];
        let engine = &mut self.devices.engine;
        engine.rsa_result(buffer);
        let size = engine.decode_rsa_oaep_sha256(&mut key_source, buffer, label_digest);
        ensure(size == key_source.len(), CallError::InvalidArgument)?;
        Ok(self.prepare_es_key(&key_source, key_type, generation))
    }
}

#[cfg(test)]
mod tests {
    use ams_crypto::{Sha256, mgf1_xor, sha256};

    use super::*;
    use crate::testing::Setup;
    use crate::testing::vectors::{RSA_MODULUS, RSA_PRIVATE_EXPONENT};

    const PAGE: u64 = 0x8123_4000;
    const MESSAGE: u64 = PAGE + 0x100;
    const MODULUS: u64 = PAGE + 0x200;
    const EXPONENT: u64 = PAGE + 0x300;
    const RESULT: u64 = PAGE + 0x800;

    fn number(text: &str) -> [u8; RSA_SIZE] {
        core::array::from_fn(|index| u8::from_str_radix(&text[index * 2..][..2], 16).unwrap())
    }

    fn setup() -> Setup {
        let mut setup = Setup::erista();
        setup.monitor.platform.core = 3;
        setup.pages.borrow_mut().insert(PAGE, vec![0; 0x1000]);
        store(&setup, MODULUS, &number(RSA_MODULUS));
        store(&setup, EXPONENT, &[0, 1, 0, 1]);
        setup
    }

    fn store(setup: &Setup, address: u64, data: &[u8]) {
        let mut pages = setup.pages.borrow_mut();
        let page = pages.get_mut(&PAGE).unwrap();
        page[(address - PAGE) as usize..][..data.len()].copy_from_slice(data);
    }

    fn call(setup: &mut Setup, arguments: [u64; 8]) -> [u64; 2] {
        let mut arguments = Arguments(arguments);
        assert_eq!(setup.monitor.handle_call(0, &mut arguments), None);
        [arguments.0[0], arguments.0[1]]
    }

    fn start(setup: &mut Setup, arguments: [u64; 8]) -> u64 {
        let [result, key] = call(setup, arguments);
        assert_eq!(result, 0);
        key
    }

    /// Lets the engine finish a step. Returns true if the operation is done.
    fn finish_step(setup: &mut Setup) -> bool {
        setup.saved_pending_interrupts();
        setup.raise_interrupt(3, 90);
        assert_eq!(setup.monitor.handle_interrupt(), None);
        setup.saved_pending_interrupts() == [44]
    }

    fn result(setup: &mut Setup, key: u64, size: usize) -> Vec<u8> {
        let arguments = [0xC300_0404, key, RESULT, size as u64, 0, 0, 0, 0];
        assert_eq!(call(setup, arguments), [0, 0]);
        assert!(!setup.monitor.is_engine_locked);
        setup.pages.borrow()[&PAGE][0x800..][..size].to_vec()
    }

    const ENCRYPT: [u64; 8] = [0xC300_0E05, MESSAGE, EXPONENT, MODULUS, 4, 0, 0, 0];

    fn encrypt(setup: &mut Setup, message: &[u8; RSA_SIZE]) {
        store(setup, MESSAGE, message);
        let key = start(setup, ENCRYPT);
        assert!(finish_step(setup));
        let encrypted = result(setup, key, RSA_SIZE);
        assert_ne!(encrypted, message);
        store(setup, MESSAGE, &encrypted);
    }

    fn decrypt_with(mode: u64) -> [u64; 8] {
        [0xC300_060F, MESSAGE, MODULUS, mode, 0, 0, 0, 0]
    }

    #[test]
    fn tests_a_key_pair_only_once() {
        let mut setup = setup();
        let message = [0x5A; RSA_SIZE];
        encrypt(&mut setup, &message);
        let exponent = number(RSA_PRIVATE_EXPONENT);
        setup
            .monitor
            .import_rsa_exponent(ImportRsaKey::Ssl, &exponent);

        let key = start(&mut setup, decrypt_with(1));
        assert!(!finish_step(&mut setup));
        assert!(!finish_step(&mut setup));
        assert!(finish_step(&mut setup));
        assert_eq!(result(&mut setup, key, RSA_SIZE), message);

        let key = start(&mut setup, decrypt_with(1));
        assert!(finish_step(&mut setup));
        assert_eq!(result(&mut setup, key, RSA_SIZE), message);
    }

    #[test]
    fn refuses_a_modulus_that_does_not_fit() {
        let mut setup = setup();
        let mut exponent = number(RSA_PRIVATE_EXPONENT);
        exponent[RSA_SIZE - 1] ^= 2;
        setup
            .monitor
            .import_rsa_exponent(ImportRsaKey::EsClientCert, &exponent);
        let key = start(&mut setup, decrypt_with(2));
        assert!(!finish_step(&mut setup));
        assert!(finish_step(&mut setup));
        let get_result = [0xC300_0003, key, 0, 0, 0, 0, 0, 0];
        assert_eq!(call(&mut setup, get_result), [0, 2]);
        assert!(setup.monitor.is_engine_locked);
    }

    #[test]
    fn checks_arguments() {
        let mut setup = setup();
        let mut check = |index: usize, value| {
            let mut arguments = ENCRYPT;
            arguments[index] = value;
            assert_eq!(call(&mut setup, arguments)[0], 2);
            assert!(!setup.monitor.is_engine_locked);
        };
        check(1, 0x7000_0000);
        check(1, PAGE + 0xF01);
        check(2, PAGE + 0xFFD);
        check(3, PAGE + 0x1000);
        check(4, 3);
        check(4, 0x104);
        for mode in [3, 0x100] {
            assert_eq!(call(&mut setup, decrypt_with(mode))[0], 2);
        }
    }

    fn encode(message: &[u8], label_digest: &Sha256Hash) -> [u8; RSA_SIZE] {
        let mut encoded = [0; RSA_SIZE];
        let (seed, data) = encoded[1..].split_at_mut(32);
        seed.fill(0x3C);
        data[..32].copy_from_slice(label_digest);
        let start = data.len() - message.len();
        data[start - 1] = 1;
        data[start..].copy_from_slice(message);
        mgf1_xor::<Sha256>(data, seed);
        mgf1_xor::<Sha256>(seed, data);
        encoded
    }

    #[test]
    fn unwraps_title_keys() {
        let mut setup = setup();
        let digest = sha256(b"label");
        let label =
            [0, 8, 16, 24].map(|start| u64::from_le_bytes(*digest[start..].first_chunk().unwrap()));
        let title_key = [0x77; 16];
        encrypt(&mut setup, &encode(&title_key, &digest));
        let [a, b, c, d] = label;
        let unwrap = [0xC300_0610, MESSAGE, MODULUS, a, b, c, d, 1 | 1 << 6];
        let not_initialized = CallError::NotInitialized as u64;
        assert_eq!(call(&mut setup, unwrap)[0], not_initialized);

        let monitor = &mut setup.monitor;
        let key = ImportRsaKey::EsDrmCert;
        monitor.import_rsa_exponent(key, &number(RSA_PRIVATE_EXPONENT));
        monitor.import_rsa_modulus(key, &number(RSA_MODULUS));
        monitor.commit_rsa_modulus(key);
        let key_type = EsKeyType::from_bits(1).unwrap();
        let expected = monitor.prepare_es_key(&title_key, key_type, 0);
        let key = start(&mut setup, unwrap);
        assert!(finish_step(&mut setup));
        assert_eq!(result(&mut setup, key, 16), expected);

        // The key is for another label.
        let mut other_label = unwrap;
        other_label[3] ^= 1;
        let key = start(&mut setup, other_label);
        assert!(finish_step(&mut setup));
        let arguments = [0xC300_0404, key, RESULT, 16, 0, 0, 0, 0];
        assert_eq!(call(&mut setup, arguments), [0, 2]);

        for option in [1 << 8, 3 << 6, 0x3F] {
            let mut arguments = unwrap;
            arguments[7] = option;
            assert_eq!(call(&mut setup, arguments)[0], 2);
        }
    }
}
