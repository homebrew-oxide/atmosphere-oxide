// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Decrypts with a service that knows its keys, and compares with the same work in software.

use std::sync::{Arc, Mutex, PoisonError};

use ams_crypto::{Aes128, BlockCipher, Ctr};
use ams_fssystem::*;
use ams_os::set_target_firmware;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::fs;
use ams_sf::{
    InNonSecureBuffer, InPointerBuffer, Object, ObjectPool, OutCopyHandle, OutNonSecureBuffer,
    OutPointerBuffer, Result, ServerManager, Session, TargetFirmware,
};
use ams_spl::{
    AccessKey, AesKey as SplAesKey, BootReasonValue, Cmac, Fs, ICryptoInterface, IFsInterface,
    IGeneralInterface, IvCtr, KeySource, Spl,
};
use ams_svc_user::simulation;

#[path = "../../ams-crypto/tests/vectors/mod.rs"]
#[allow(dead_code, reason = "only the signature is used")]
mod vectors;

/// The last generation that the console knows.
const KNOWN_GENERATION: u8 = 20;

#[derive(Default)]
struct State {
    slots: [Option<AesKey>; 8],
    taken: [bool; 8],
    loads: usize,
}

/// A service whose access keys are the real keys.
struct Service(&'static Mutex<State>);

fn encrypt(key: &AesKey, mut block: AesKey) -> AesKey {
    Aes128::new(key).encrypt_block(&mut block);
    block
}

fn decrypt(key: &AesKey, mut block: AesKey) -> AesKey {
    Aes128::new(key).decrypt_block(&mut block);
    block
}

fn kek(source: &KeySource, generation: u8) -> AesKey {
    encrypt(&source.0, [generation; 16])
}

impl Service {
    fn load(&self, key_slot: i32, key: AesKey) -> Result {
        let mut state = self.0.lock().unwrap();
        assert!(state.taken[key_slot as usize]);
        state.slots[key_slot as usize] = Some(key);
        state.loads += 1;
        Ok(())
    }
}

impl IGeneralInterface for Service {
    fn get_config(&self, _: u32) -> Result<u64> {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn modular_exponentiate(
        &self,
        _: OutPointerBuffer<'_>,
        _: InPointerBuffer<'_>,
        _: InPointerBuffer<'_>,
        _: InPointerBuffer<'_>,
    ) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn set_config(&self, _: u32, _: u64) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn generate_random_bytes(&self, _: OutPointerBuffer<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn is_development(&self) -> Result<bool> {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn set_boot_reason(&self, _: BootReasonValue) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn get_boot_reason(&self) -> Result<BootReasonValue> {
        Err(fs::NOT_IMPLEMENTED)
    }
}

impl ICryptoInterface for Service {
    fn generate_aes_kek(
        &self,
        source: KeySource,
        generation: u32,
        option: u32,
    ) -> Result<AccessKey> {
        assert_eq!(option, 0);
        if generation > KNOWN_GENERATION.into() {
            return Err(fs::OUT_OF_RANGE);
        }
        Ok(AccessKey(kek(&source, generation as u8)))
    }

    fn load_aes_key(&self, key_slot: i32, access_key: AccessKey, source: KeySource) -> Result {
        self.load(key_slot, decrypt(&access_key.0, source.0))
    }

    fn generate_aes_key(&self, access_key: AccessKey, source: KeySource) -> Result<SplAesKey> {
        Ok(SplAesKey(decrypt(&access_key.0, source.0)))
    }

    fn decrypt_aes_key(&self, _: KeySource, _: u32, _: u32) -> Result<SplAesKey> {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn compute_ctr(
        &self,
        mut output: OutNonSecureBuffer<'_>,
        key_slot: i32,
        input: InNonSecureBuffer<'_>,
        iv: IvCtr,
    ) -> Result {
        let mut data = vec![0; input.len()];
        input.copy_to(&mut data);
        let key = self.0.lock().unwrap().slots[key_slot as usize].unwrap();
        Ctr::new(Aes128::new(&key), &iv.0).apply(&mut data);
        output.copy_from(&data);
        Ok(())
    }

    fn compute_cmac(&self, _: i32, _: InPointerBuffer<'_>) -> Result<Cmac> {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn allocate_aes_key_slot(&self) -> Result<i32> {
        let taken = &mut self.0.lock().unwrap().taken;
        let free = taken.iter().position(|taken| !taken).unwrap();
        taken[free] = true;
        Ok(free as i32)
    }

    fn deallocate_aes_key_slot(&self, key_slot: i32) -> Result {
        self.0.lock().unwrap().taken[key_slot as usize] = false;
        Ok(())
    }

    fn get_aes_key_slot_available_event(&self) -> Result<OutCopyHandle> {
        Err(fs::NOT_IMPLEMENTED)
    }
}

impl IFsInterface for Service {
    fn decrypt_and_store_gc_key_deprecated(
        &self,
        _: InPointerBuffer<'_>,
        _: AccessKey,
        _: KeySource,
        _: u32,
    ) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn decrypt_and_store_gc_key(
        &self,
        _: InPointerBuffer<'_>,
        _: AccessKey,
        _: KeySource,
    ) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn decrypt_gc_message(
        &self,
        _: OutPointerBuffer<'_>,
        _: InPointerBuffer<'_>,
        _: InPointerBuffer<'_>,
        _: InPointerBuffer<'_>,
    ) -> Result<u32> {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn generate_specific_aes_key(&self, _: KeySource, _: u32, _: u32) -> Result<SplAesKey> {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn load_prepared_aes_key(&self, key_slot: i32, access_key: AccessKey) -> Result {
        self.load(key_slot, access_key.0)
    }

    fn get_package2_hash(&self, _: OutPointerBuffer<'_>) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }
}

fn hex<const N: usize>(text: &str) -> [u8; N] {
    std::array::from_fn(|index| u8::from_str_radix(&text[2 * index..][..2], 16).unwrap())
}

fn keys() -> NcaKeys {
    let modulus = hex(vectors::RSA_MODULUS);
    let mut other_modulus = modulus;
    other_modulus[5] ^= 1;
    NcaKeys {
        header_sign_1_key_moduli: [modulus, other_modulus],
        key_area_encryption_key_sources: [
            KeySource(*b"test application"),
            KeySource(*b"test ocean key.."),
            KeySource(*b"test system key."),
        ],
        header_encryption_key_source: KeySource(*b"test header kek."),
        header_encrypted_encryption_keys: [[1; 16], [2; 16]],
    }
}

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn with_service(test: impl FnOnce(&'static Spl<Fs>, &'static Mutex<State>) + Send + 'static) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    simulation::run(move || {
        set_target_firmware(TargetFirmware::CURRENT);
        let state = leak(Mutex::new(State::default()));
        let pool = leak(ObjectPool::<Service, 1>::new());
        let server = leak(ServerManager::<2, 2, 0x800>::new());
        let object: Object<dyn IFsInterface> = pool.insert(Service(state)).unwrap();
        let thread = leak(ThreadStorage::<0x8000>::new())
            .spawn(&ThreadOptions::new("server", 16), || server.run())
            .unwrap();
        let session = Session::new(server.connect(object).unwrap()).unwrap();
        test(leak(Spl::from_session(session)), state);
        server.request_stop();
        thread.join();
    });
}

fn check_decryption(crypto: &dyn NcaCrypto, key: &AesCtrKey, plain_key: &AesKey) {
    let data: Vec<u8> = (0..0x5000).map(|index| ((index * 7) >> 3) as u8).collect();
    let iv = aes_ctr_iv(0x1234_5678_9ABC_DEF0, 0x7000);
    let mut expected = data.clone();
    Ctr::new(Aes128::new(plain_key), &iv).apply(&mut expected);
    let mut output = vec![0; data.len()];
    crypto.decrypt_aes_ctr(&mut output, &data, key, &iv);
    assert!(output == expected);
}

#[test]
fn keys_are_decrypted() {
    with_service(|spl, state| {
        let keys = keys();
        let crypto = SplNcaCrypto::new(spl, &keys).unwrap();
        let encrypted = *b"an encrypted key";

        for (index, source) in (0..).zip(&keys.key_area_encryption_key_sources) {
            for generation in [0, 1, KNOWN_GENERATION] {
                let key_type = KeyType::key_area(index, generation);
                let expected = decrypt(&kek(source, generation), encrypted);
                assert_eq!(crypto.generate_key(&encrypted, key_type), expected);

                let key = AesCtrKey::Internal {
                    encrypted_key: encrypted,
                    key_index: index,
                    key_generation: generation,
                };
                check_decryption(&crypto, &key, &expected);
            }
        }
        let header_kek = kek(&keys.header_encryption_key_source, 0);
        for key_type in [KeyType::NCA_HEADER_KEY_1, KeyType::NCA_HEADER_KEY_2] {
            let expected = decrypt(&header_kek, encrypted);
            assert_eq!(crypto.generate_key(&encrypted, key_type), expected);
        }
        let without_kek = decrypt(&[0; 16], encrypted);
        for key_type in [
            KeyType::key_area(0, KNOWN_GENERATION + 1),
            KeyType::NCA_EXTERNAL_KEY,
            KeyType(-1),
        ] {
            assert_eq!(crypto.generate_key(&encrypted, key_type), without_kek);
        }

        drop(crypto);
        assert_eq!(state.lock().unwrap().taken, [false; 8]);
    });
}

#[test]
fn key_slots_are_reused() {
    with_service(|spl, state| {
        let crypto = SplNcaCrypto::new(spl, &keys()).unwrap();
        let loads = |numbers: &[u8]| {
            state.lock().unwrap().loads = 0;
            for &number in numbers {
                let key = [number; 16];
                check_decryption(&crypto, &AesCtrKey::External(key), &key);
            }
            state.lock().unwrap().loads
        };
        assert_eq!(loads(&[1, 1, 2, 3, 2, 1]), 3);
        assert_eq!(loads(&[3, 1, 2]), 0);
        // The key 3 was not used for the longest time.
        assert_eq!(loads(&[4, 1, 2, 4]), 1);
        assert_eq!(loads(&[3]), 1);
        crypto.invalidate_hardware_aes_key();
        assert_eq!(loads(&[3, 2, 4, 3]), 3);
    });
}

#[test]
fn signatures_are_checked() {
    with_service(|spl, _| {
        let crypto = SplNcaCrypto::new(spl, &keys()).unwrap();
        let signature = hex(vectors::PSS_SIGNATURE);
        assert!(crypto.verify_sign_1(&signature, b"message", 0));
        assert!(!crypto.verify_sign_1(&signature, b"massage", 0));
        assert!(!crypto.verify_sign_1(&signature, b"message", 1));
        assert!(!crypto.verify_sign_1(&signature, b"message", 2));

        let mut keys = keys();
        keys.header_sign_1_key_moduli[1] = [0; 0x100];
        let error = SplNcaCrypto::new(spl, &keys).unwrap_err();
        assert!(fs::INVALID_ARGUMENT.contains(error));
    });
}

#[test]
fn archives_with_plain_headers_are_for_developers() {
    with_service(|spl, _| {
        let keys = keys();
        let crypto = Arc::new(SplNcaCrypto::new(spl, &keys).unwrap());
        for is_development in [false, true] {
            let configuration = keys.configuration(crypto.clone(), is_development);
            assert_eq!(configuration.is_plaintext_header_available, is_development);
            assert!(matches!(
                configuration.header_decryption,
                NcaHeaderDecryption::EncryptedKeys([[1, ..], [2, ..]])
            ));
        }
    });
}

#[test]
fn acid_keys_repeat() {
    let keys = AcidSignatureKeys {
        moduli: [[1; 0x100], [2; 0x100]],
    };
    let first_bytes = [0, 1, 2, 3].map(|generation| keys.modulus(generation)[0]);
    assert_eq!(first_bytes, [1, 2, 1, 2]);
    let valid = [0, 1, 2].map(AcidSignatureKeys::is_valid_generation);
    assert_eq!(valid, [true, true, false]);
}
