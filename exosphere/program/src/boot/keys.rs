// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Derives the keys that the monitor works with.

use ams_crypto::{clear, constant_time_eq};
use ams_exo_boot::{VolatileKeys, key_generation, key_slots};
use ams_exo_se::{AesKeySlot, KeySize, KeySlotLock, RsaKeySlot};
use ams_exo_soc::fuse::SocType;

use crate::Monitor;
use crate::platform::Platform;

const ZERO_BLOCK: [u8; 16] = [0; 16];

impl<P: Platform> Monitor<P> {
    /// Locks the key slots and fills those of the monitor. On Erista, the boot
    /// loader has put the master key and the device keys into their slots.
    ///
    /// # Panics
    ///
    /// Panics if the master key is not a known one.
    #[doc(alias = "InitializeKeys")]
    pub(super) fn initialize_keys(&mut self, keys: &VolatileKeys) {
        let engine = &mut self.devices.engine;
        for slot in AesKeySlot::all() {
            engine.lock_aes_key_slot(slot, KeySlotLock::ALL_READ);
        }
        let secure = KeySlotLock::KEY_USE | KeySlotLock::PER_KEY;
        for slot in AesKeySlot::all().skip(key_slots::SECMON_START.index()) {
            engine.lock_aes_key_slot(slot, secure);
        }
        let unused = key_slots::USER_LAST.index() + 1..key_slots::SECMON_START.index();
        for slot in AesKeySlot::all().skip(unused.start).take(unused.len()) {
            engine.lock_aes_key_slot(slot, KeySlotLock::ALL_KEK);
        }
        for slot in RsaKeySlot::all() {
            engine.lock_rsa_key_slot(slot, secure | KeySlotLock::KEY_READ);
        }
        engine.initialize_random();

        let is_production = self.context.secmon.is_production();
        let is_mariko = self.context.secmon.soc_type() == SocType::Mariko;
        if is_mariko {
            self.derive_master_kek_mariko(keys, is_production);
        }
        let engine = &mut self.devices.engine;
        engine.lock_aes_key_slot(key_slots::DEVICE, KeySlotLock::ALL_KEK);
        if is_mariko {
            engine.set_encrypted_aes_key(
                key_slots::MASTER,
                key_slots::MASTER_KEK,
                KeySize::Bits128,
                &keys.master_key_source,
            );
        }

        engine.lock_aes_key_slot(key_slots::MASTER, KeySlotLock::ALL_KEY);
        self.set_up_random_key(key_slots::RANDOM_FOR_KEY_STORAGE_WRAP, KeySlotLock::ALL_KEY);
        self.derive_master_keys(keys, is_production);
        let engine = &mut self.devices.engine;
        engine.lock_aes_key_slot(key_slots::MASTER, KeySlotLock::ALL_KEK);
        self.derive_device_master_keys(keys, is_production, is_mariko);
        let engine = &mut self.devices.engine;
        engine.lock_aes_key_slot(key_slots::DEVICE_MASTER, KeySlotLock::ALL_KEK);
        self.set_up_random_key(key_slots::RANDOM_FOR_USER_WRAP, KeySlotLock::ALL_KEK);
    }

    #[doc(alias = "DeriveMasterKekAndDeviceKeyMariko")]
    fn derive_master_kek_mariko(&mut self, keys: &VolatileKeys, is_production: bool) {
        let engine = &mut self.devices.engine;
        let roots = [key_slots::MARIKO_KEK, key_slots::SECURE_BOOT];
        for slot in AesKeySlot::all().filter(|slot| !roots.contains(slot)) {
            engine.clear_aes_key_slot(slot);
        }
        for slot in AesKeySlot::all() {
            engine.clear_aes_key_slot2(slot);
        }
        engine.set_encrypted_aes_key(
            key_slots::MASTER_KEK,
            key_slots::MARIKO_KEK,
            KeySize::Bits128,
            keys.mariko_master_kek_source(is_production),
        );
        engine.set_encrypted_aes_key(
            key_slots::DEVICE_MASTER_KEY_SOURCE_KEK_MARIKO,
            key_slots::SECURE_BOOT,
            KeySize::Bits128,
            &keys.device_master_key_source_kek_source,
        );
        engine.clear_aes_key_slot(key_slots::MARIKO_KEK);
    }

    /// Fills a slot with a key that nobody knows.
    #[doc(alias = "SetupRandomKey")]
    fn set_up_random_key(&mut self, slot: AesKeySlot, lock: KeySlotLock) {
        let engine = &mut self.devices.engine;
        let mut key = ZERO_BLOCK;
        engine.random_bytes(&mut key);
        let kek = key_slots::DEVICE_MASTER;
        engine.set_encrypted_aes_key(slot, kek, KeySize::Bits128, &key);
        clear(&mut key);
        engine.lock_aes_key_slot(slot, lock);
    }

    /// Returns true if the master key has this generation. Each vector decrypts
    /// to the key before it, and the first one to zeros.
    #[doc(alias = "TestKeyGeneration")]
    fn is_key_generation(&mut self, vectors: &[[u8; 16]], generation: usize) -> bool {
        let engine = &mut self.devices.engine;
        let mut slot = key_slots::MASTER;
        for vector in vectors[1..=generation].iter().rev() {
            engine.set_encrypted_aes_key(key_slots::TEMPORARY, slot, KeySize::Bits128, vector);
            slot = key_slots::TEMPORARY;
        }
        constant_time_eq(&engine.decrypt_aes128_block(slot, &vectors[0]), &ZERO_BLOCK)
    }

    #[doc(alias = "DeriveAllMasterKeys")]
    #[doc(alias = "DetermineKeyGeneration")]
    fn derive_master_keys(&mut self, keys: &VolatileKeys, is_production: bool) {
        let vectors = keys.master_key_vectors(is_production);
        let generation = (0..key_generation::COUNT)
            .find(|&generation| self.is_key_generation(vectors, generation))
            .expect("unknown master key");
        self.context.secmon.key_generation = generation as u32;

        let mut slot = key_slots::MASTER;
        for old in (0..generation).rev() {
            let engine = &mut self.devices.engine;
            let mut key = engine.decrypt_aes128_block(slot, &vectors[old + 1]);
            engine.set_aes_key(key_slots::TEMPORARY, &key);
            slot = key_slots::TEMPORARY;
            self.set_master_key(old, &key);
            clear(&mut key);
        }
    }

    #[doc(alias = "DeriveAllDeviceMasterKeys")]
    fn derive_device_master_keys(
        &mut self,
        keys: &VolatileKeys,
        is_production: bool,
        is_mariko: bool,
    ) {
        let current = self.context.secmon.key_generation as usize;
        let source_kek = match is_mariko {
            true => key_slots::DEVICE_MASTER_KEY_SOURCE_KEK_MARIKO,
            false => key_slots::DEVICE_MASTER_KEY_SOURCE_KEK_ERISTA,
        };
        let sources = keys
            .device_master_kek_sources(is_production)
            .iter()
            .zip(&keys.device_master_key_source_sources);
        for (generation, (kek_source, source_source)) in (key_generation::V4_0_0..).zip(sources) {
            let temporary = key_slots::TEMPORARY;
            self.load_master_key(temporary, key_generation::V1_0_0);
            let engine = &mut self.devices.engine;
            engine.set_encrypted_aes_key(temporary, temporary, KeySize::Bits128, kek_source);
            let mut key = engine.decrypt_aes128_block(source_kek, source_source);
            if generation == current {
                let slot = key_slots::DEVICE_MASTER;
                engine.set_encrypted_aes_key(slot, temporary, KeySize::Bits128, &key);
            } else {
                key = engine.decrypt_aes128_block(temporary, &key);
                self.set_device_master_key(generation, &key);
            }
            clear(&mut key);
        }

        // On Erista, this slot still has the secure boot key.
        let engine = &mut self.devices.engine;
        let slot = key_slots::DEVICE_MASTER_KEY_SOURCE_KEK_MARIKO;
        engine.clear_aes_key_slot(slot);
        engine.lock_aes_key_slot(slot, KeySlotLock::ALL_KEK);
    }
}

#[cfg(test)]
mod tests {
    use ams_common::TargetFirmware;
    use ams_exo_soc::fuse::HardwareType;

    use super::*;
    use crate::testing::{Setup, TestKeys, decrypt};

    /// Checks all keys that come from the master key and from the console.
    fn check_keys(setup: &mut Setup, keys: &TestKeys, source_kek: &[u8; 16]) {
        let engine = setup.engine.clone();
        let current = keys.master_keys.len() - 1;
        let master = key_slots::MASTER.index();
        assert_eq!(engine.aes_slot(master).key[..16], keys.master_keys[current]);
        let generation = setup.monitor.context.secmon.key_generation;
        assert_eq!(generation as usize, current);

        let wrap = &engine
            .aes_slot(key_slots::RANDOM_FOR_KEY_STORAGE_WRAP.index())
            .key[..16];
        for (index, key) in keys.master_keys[..current].iter().enumerate() {
            let sealed = &setup.monitor.context.sealed_master_keys[index];
            assert_eq!(decrypt(wrap, sealed), *key);
        }
        for index in 0..key_generation::OLD_DEVICE_MASTER_KEY_COUNT {
            let sources = &keys.volatile;
            let kek = decrypt(
                &keys.master_keys[0],
                &sources.prod_device_master_kek_sources[index],
            );
            let source = decrypt(source_kek, &sources.device_master_key_source_sources[index]);
            let expected = decrypt(&kek, &source);
            if index + key_generation::V4_0_0 == current {
                let slot = key_slots::DEVICE_MASTER.index();
                assert_eq!(engine.aes_slot(slot).key[..16], expected);
            } else {
                let sealed = &setup.monitor.context.sealed_device_keys[index];
                assert_eq!(decrypt(wrap, sealed), expected);
            }
        }
    }

    #[test]
    fn derives_the_keys_of_erista() {
        let mut setup = Setup::erista();
        let keys = TestKeys::new();
        let engine = &setup.engine;
        engine.set_aes_key(
            key_slots::MASTER.index(),
            &keys.master_keys[key_generation::CURRENT],
        );
        engine.set_aes_key(10, &[0x77; 16]);
        engine.set_aes_key(14, &[0x88; 16]);
        setup.monitor.initialize_keys(&keys.volatile);
        check_keys(&mut setup, &keys, &[0x77; 16]);
        assert_eq!(setup.engine.aes_slot(14).key, [0; 32]);
    }

    #[test]
    fn derives_the_keys_of_mariko() {
        let mut setup = Setup::new(HardwareType::Iowa, TargetFirmware::CURRENT);
        let mut keys = TestKeys::new();
        let engine = &setup.engine;
        let (kek, secure_boot_key) = ([0x12; 16], [0x34; 16]);
        engine.set_aes_key(key_slots::MARIKO_KEK.index(), &kek);
        engine.set_aes_key(key_slots::SECURE_BOOT.index(), &secure_boot_key);
        engine.set_aes_key(3, &[1; 16]);
        let master_kek = decrypt(&kek, &keys.volatile.mariko_prod_master_kek_source);
        keys.set_master_key_source(&master_kek);
        setup.monitor.initialize_keys(&keys.volatile);
        let source = &keys.volatile.device_master_key_source_kek_source;
        check_keys(&mut setup, &keys, &decrypt(&secure_boot_key, source));
        assert_eq!(setup.engine.aes_slot(3).key, [0; 32]);
    }

    #[test]
    #[should_panic(expected = "unknown master key")]
    fn needs_the_right_master_key() {
        let mut setup = Setup::erista();
        setup
            .engine
            .set_aes_key(key_slots::MASTER.index(), &[0x55; 16]);
        setup.monitor.initialize_keys(&TestKeys::new().volatile);
    }

    #[test]
    fn locks_the_slots() {
        let mut setup = Setup::erista();
        let keys = TestKeys::new();
        let engine = setup.engine.clone();
        engine.set_aes_key(
            key_slots::MASTER.index(),
            &keys.master_keys[key_generation::CURRENT],
        );
        setup.monitor.initialize_keys(&keys.volatile);
        for slot in 0..16 {
            assert!(engine.is_aes_slot_locked(slot, KeySlotLock::KEY_READ));
            let is_fixed = !matches!(slot, 0..=5 | 8 | 9);
            assert_eq!(
                engine.is_aes_slot_locked(slot, KeySlotLock::KEY_WRITE),
                is_fixed
            );
        }
    }
}
