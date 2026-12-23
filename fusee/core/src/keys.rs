// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Derives the keys that the boot loader and the secure monitor start with.

use core::fmt;

use ams_crypto::constant_time_eq;
use ams_exo_boot::key_generation::{
    COUNT, CURRENT, OLD_DEVICE_MASTER_KEY_COUNT, OLD_MASTER_KEY_COUNT, V1_0_0, V4_0_0,
};
use ams_exo_boot::key_slots;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_se::{AesBlock, AesKeySlot, KeySize, RSA_SIZE, SecurityEngine};
use ams_exo_soc::DmaMemory;
use ams_exo_soc::fuse::SocType;
use ams_reg::Registers;
use bytemuck::{Pod, Zeroable};

use crate::{Error, Result};

/// Everything that the boot loader has to know to derive keys.
///
/// It belongs to Nintendo, so it is an input of the build.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct KeySources {
    #[doc(alias = "MarikoMasterKekSource")]
    pub mariko_master_kek: AesBlock,
    #[doc(alias = "MarikoMasterKekSourceDev")]
    pub mariko_dev_master_kek: AesBlock,
    #[doc(alias = "EristaMasterKekSource")]
    pub erista_master_kek: AesBlock,
    #[doc(alias = "KeyblobKeySource")]
    pub keyblob_key: AesBlock,
    #[doc(alias = "MasterKeySource")]
    pub master_key: AesBlock,
    #[doc(alias = "DeviceKeySource")]
    pub device_key: AesBlock,
    #[doc(alias = "DeviceMasterKeySourceKekSource")]
    pub device_master_key_source_kek: AesBlock,
    #[doc(alias = "DeviceMasterKeySourceSources")]
    pub device_master_key_sources: [AesBlock; OLD_DEVICE_MASTER_KEY_COUNT],
    #[doc(alias = "DeviceMasterKekSources")]
    pub device_master_keks: [AesBlock; OLD_DEVICE_MASTER_KEY_COUNT],
    #[doc(alias = "DeviceMasterKekSourcesDev")]
    pub dev_device_master_keks: [AesBlock; OLD_DEVICE_MASTER_KEY_COUNT],
    /// The first one decrypts to zeros with the first master key. Each of the
    /// others decrypts to the key before.
    #[doc(alias = "MasterKeySources")]
    pub master_keys: [AesBlock; COUNT],
    #[doc(alias = "MasterKeySourcesDev")]
    pub dev_master_keys: [AesBlock; COUNT],
    #[doc(alias = "GeneratePersonalizedAesKeyKekKekSource")]
    pub personalized_kek_kek: AesBlock,
    #[doc(alias = "GeneratePersonalizedAesKeyKeyKekSource")]
    pub personalized_key_kek: AesBlock,
    #[doc(alias = "BisKekSource")]
    pub storage_kek: AesBlock,
    #[doc(alias = "BisPartitionSystemKeySources")]
    pub system_partition_keys: [AesBlock; 2],
    #[doc(alias = "Package2KeySource")]
    pub package2_key: AesBlock,
    /// Not a key source. It goes into the header of the wake-up firmware.
    #[doc(alias = "PkcModulusErista")]
    pub warmboot_modulus: [u8; RSA_SIZE],
    #[doc(alias = "PkcModulusDevelopmentErista")]
    pub dev_warmboot_modulus: [u8; RSA_SIZE],
}

impl fmt::Debug for KeySources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeySources").finish_non_exhaustive()
    }
}

/// The older keys. The newest ones stay in the security engine.
pub struct Keys {
    #[doc(alias = "MasterKeys")]
    master_keys: [AesBlock; OLD_MASTER_KEY_COUNT],
    #[doc(alias = "DeviceMasterKeys")]
    device_master_keys: [AesBlock; OLD_DEVICE_MASTER_KEY_COUNT],
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keys").finish_non_exhaustive()
    }
}

/// What the keys depend on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Console {
    pub soc_type: SocType,
    pub is_production: bool,
    /// The number in the fuses, which starts at one.
    pub device_unique_key_generation: u32,
}

/// Puts a key into a slot that is encrypted with the key in another one.
fn load<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
    engine: &mut SecurityEngine<R, M>,
    destination: AesKeySlot,
    key_encryption_key: AesKeySlot,
    source: &AesBlock,
) {
    engine.set_encrypted_aes_key(destination, key_encryption_key, KeySize::Bits128, source);
}

impl Keys {
    /// Derives all keys. On Erista, the firmware of the TSEC must have run.
    ///
    /// The slots of the secure monitor have what it expects afterwards.
    #[doc(alias = "DeriveKeysErista")]
    #[doc(alias = "DeriveKeysMariko")]
    pub fn derive<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
        engine: &mut SecurityEngine<R, M>,
        sources: &KeySources,
        console: &Console,
    ) -> Result<Self> {
        let master = key_slots::BOOTLOADER_MASTER;
        let source_kek = key_slots::DEVICE_MASTER_KEY_SOURCE_KEK_ERISTA;
        let device = key_slots::DEVICE;
        if console.soc_type == SocType::Mariko {
            load(
                engine,
                source_kek,
                key_slots::SECURE_BOOT,
                &sources.device_master_key_source_kek,
            );
            let source = match console.is_production {
                true => &sources.mariko_master_kek,
                false => &sources.mariko_dev_master_kek,
            };
            load(engine, master, key_slots::MARIKO_KEK, source);
            load(engine, master, master, &sources.master_key);
        } else {
            let keyblob_key = engine.decrypt_aes128_block(key_slots::TSEC, &sources.keyblob_key);
            load(engine, device, key_slots::SECURE_BOOT, &keyblob_key);
            let root = match console.is_production {
                true => key_slots::TSEC_ROOT,
                false => key_slots::TSEC_ROOT_DEV,
            };
            let master_kek = key_slots::MASTER_KEK;
            load(engine, master_kek, root, &sources.erista_master_kek);
            load(engine, master, master_kek, &sources.master_key);
            load(engine, key_slots::MASTER, master_kek, &sources.master_key);
            load(
                engine,
                source_kek,
                device,
                &sources.device_master_key_source_kek,
            );
            load(engine, device, device, &sources.device_key);
        }

        let mut keys = Self {
            master_keys: Zeroable::zeroed(),
            device_master_keys: Zeroable::zeroed(),
        };
        keys.derive_master_keys(engine, sources, console.is_production)?;
        keys.derive_device_master_keys(engine, sources, console);
        keys.derive_system_partition_keys(engine, sources, console)?;
        Ok(keys)
    }

    #[doc(alias = "DeriveMasterKeys")]
    fn derive_master_keys<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
        &mut self,
        engine: &mut SecurityEngine<R, M>,
        sources: &KeySources,
        is_production: bool,
    ) -> Result<()> {
        let temporary = key_slots::BOOTLOADER_TEMPORARY;
        let sources = match is_production {
            true => &sources.master_keys,
            false => &sources.dev_master_keys,
        };
        let mut slot = key_slots::BOOTLOADER_MASTER;
        for (key, source) in self.master_keys.iter_mut().zip(&sources[1..]).rev() {
            *key = engine.decrypt_aes128_block(slot, source);
            engine.set_aes_key(temporary, key);
            slot = temporary;
        }
        let zeros = engine.decrypt_aes128_block(temporary, &sources[V1_0_0]);
        let is_right = constant_time_eq(&zeros, &AesBlock::default());
        is_right.then_some(()).ok_or(Error::WrongMasterKeys)
    }

    #[doc(alias = "DeriveDeviceMasterKeys")]
    fn derive_device_master_keys<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
        &mut self,
        engine: &mut SecurityEngine<R, M>,
        sources: &KeySources,
        console: &Console,
    ) {
        let temporary = key_slots::BOOTLOADER_TEMPORARY;
        let keks = match console.is_production {
            true => &sources.device_master_keks,
            false => &sources.dev_device_master_keks,
        };
        let sources = keks.iter().zip(&sources.device_master_key_sources);
        let keys = self.device_master_keys.iter_mut().zip(sources);
        for (generation, (key, (kek, source))) in (V4_0_0..).zip(keys) {
            engine.set_aes_key(temporary, &self.master_keys[V1_0_0]);
            load(engine, temporary, temporary, kek);
            let source_kek = key_slots::DEVICE_MASTER_KEY_SOURCE_KEK_ERISTA;
            let source = engine.decrypt_aes128_block(source_kek, source);
            let is_mariko = console.soc_type == SocType::Mariko;
            if generation == CURRENT {
                let slot = key_slots::BOOTLOADER_DEVICE_MASTER;
                load(engine, slot, temporary, &source);
                if !is_mariko {
                    load(engine, key_slots::DEVICE_MASTER, temporary, &source);
                }
            } else {
                *key = engine.decrypt_aes128_block(temporary, &source);
                // Mariko has no other key for the first generation.
                if is_mariko && generation == V4_0_0 {
                    engine.set_aes_key(key_slots::DEVICE, key);
                }
            }
        }
    }

    /// Derives the keys of the system partition on the eMMC.
    #[doc(alias = "DeriveBisPartitionSystemKeys")]
    #[doc(alias = "GeneratePersonalizedAesKeyForBis")]
    fn derive_system_partition_keys<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
        &self,
        engine: &mut SecurityEngine<R, M>,
        sources: &KeySources,
        console: &Console,
    ) -> Result<()> {
        let temporary = key_slots::BOOTLOADER_TEMPORARY;
        let generation = console.device_unique_key_generation.saturating_sub(1);
        let slots = [key_slots::BOOTLOADER_SYSTEM0, key_slots::BOOTLOADER_SYSTEM1];
        for (slot, source) in slots.into_iter().zip(&sources.system_partition_keys) {
            let device_master = self.load_device_master_key(engine, generation as usize)?;
            load(
                engine,
                temporary,
                device_master,
                &sources.personalized_kek_kek,
            );
            load(engine, temporary, temporary, &sources.storage_kek);
            load(engine, temporary, temporary, &sources.personalized_key_kek);
            load(engine, slot, temporary, source);
        }
        Ok(())
    }

    /// Returns a slot with the key of this generation.
    #[doc(alias = "PrepareMasterKey")]
    pub fn load_master_key<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
        &self,
        engine: &mut SecurityEngine<R, M>,
        generation: usize,
    ) -> Result<AesKeySlot> {
        if generation == CURRENT {
            return Ok(key_slots::BOOTLOADER_MASTER);
        }
        let key = self.master_keys.get(generation);
        let key = key.ok_or(Error::UnknownKeyGeneration(generation))?;
        engine.set_aes_key(key_slots::BOOTLOADER_TEMPORARY, key);
        Ok(key_slots::BOOTLOADER_TEMPORARY)
    }

    /// Returns a slot with the key of this generation.
    #[doc(alias = "PrepareDeviceMasterKey")]
    pub fn load_device_master_key<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
        &self,
        engine: &mut SecurityEngine<R, M>,
        generation: usize,
    ) -> Result<AesKeySlot> {
        if generation == V1_0_0 {
            return Ok(key_slots::DEVICE);
        }
        if generation == CURRENT {
            return Ok(key_slots::BOOTLOADER_DEVICE_MASTER);
        }
        let index = generation.saturating_sub(V4_0_0);
        let key = self.device_master_keys.get(index);
        let key = key.ok_or(Error::UnknownKeyGeneration(generation))?;
        engine.set_aes_key(key_slots::BOOTLOADER_TEMPORARY, key);
        Ok(key_slots::BOOTLOADER_TEMPORARY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestConsole, decrypt, made_up_key};

    /// Checks all slots and keys against a derivation with software.
    fn check(console: &TestConsole, keys: &Keys, source_kek: &AesBlock) {
        let slot = |slot: AesKeySlot| -> AesBlock {
            *console
                .model
                .aes_slot(slot.index())
                .key
                .first_chunk()
                .unwrap()
        };
        let sources = &console.sources;
        assert_eq!(keys.master_keys, console.master_keys[..CURRENT]);
        assert_eq!(
            slot(key_slots::BOOTLOADER_MASTER),
            console.master_keys[CURRENT]
        );
        let device_master_key = |index: usize| {
            let kek = decrypt(&console.master_keys[0], &sources.device_master_keks[index]);
            let source = decrypt(source_kek, &sources.device_master_key_sources[index]);
            decrypt(&kek, &source)
        };
        let last = OLD_DEVICE_MASTER_KEY_COUNT - 1;
        for (index, key) in keys.device_master_keys[..last].iter().enumerate() {
            assert_eq!(*key, device_master_key(index));
        }
        let newest = device_master_key(last);
        assert_eq!(slot(key_slots::BOOTLOADER_DEVICE_MASTER), newest);

        let is_mariko = console.console.soc_type == SocType::Mariko;
        let device_key = slot(key_slots::DEVICE);
        if is_mariko {
            assert_eq!(device_key, device_master_key(0));
        } else {
            assert_eq!(slot(key_slots::MASTER), console.master_keys[CURRENT]);
            assert_eq!(slot(key_slots::DEVICE_MASTER), newest);
        }
        let generation = console.console.device_unique_key_generation as usize - 1;
        let device_master = match generation {
            V1_0_0 => device_key,
            generation => device_master_key(generation - V4_0_0),
        };
        let kek_kek = decrypt(&device_master, &sources.personalized_kek_kek);
        let kek = decrypt(&kek_kek, &sources.storage_kek);
        let key_kek = decrypt(&kek, &sources.personalized_key_kek);
        let system = [key_slots::BOOTLOADER_SYSTEM0, key_slots::BOOTLOADER_SYSTEM1];
        let expected = sources
            .system_partition_keys
            .map(|source| decrypt(&key_kek, &source));
        assert_eq!(system.map(slot), expected);
    }

    #[test]
    fn derives_the_keys_of_erista() {
        for generation in [1, 4, 10, COUNT as u32] {
            let mut console = TestConsole::erista();
            console.console.device_unique_key_generation = generation;
            let secure_boot_key = made_up_key(1);
            let keys = console.derive().unwrap();
            let sources = &console.sources;
            let keyblob_key = decrypt(&made_up_key(2), &sources.keyblob_key);
            let keyblob_key = decrypt(&secure_boot_key, &keyblob_key);
            let source_kek = decrypt(&keyblob_key, &sources.device_master_key_source_kek);
            let device_key = decrypt(&keyblob_key, &sources.device_key);
            let slot = console.model.aes_slot(key_slots::DEVICE.index());
            assert_eq!(slot.key[..16], device_key);
            check(&console, &keys, &source_kek);
        }
    }

    #[test]
    fn derives_the_keys_of_mariko() {
        for generation in [1, 4, 22] {
            let mut console = TestConsole::mariko();
            console.console.device_unique_key_generation = generation;
            let keys = console.derive().unwrap();
            let source = &console.sources.device_master_key_source_kek;
            let source_kek = decrypt(&made_up_key(1), source);
            check(&console, &keys, &source_kek);
        }
    }

    #[test]
    fn needs_the_right_sources() {
        let changes: [fn(&mut KeySources); 4] = [
            |sources| sources.master_key[0] ^= 1,
            |sources| sources.master_keys[0][5] ^= 1,
            |sources| sources.master_keys[12][15] ^= 0x80,
            |sources| *sources = Zeroable::zeroed(),
        ];
        for change in changes {
            let mut console = TestConsole::erista();
            change(&mut console.sources);
            assert_eq!(console.derive().err(), Some(Error::WrongMasterKeys));
        }
        // A console for developers has other keys.
        let mut console = TestConsole::erista();
        console.console.is_production = false;
        assert_eq!(console.derive().err(), Some(Error::WrongMasterKeys));
    }

    #[test]
    fn refuses_unknown_generations() {
        let mut console = TestConsole::erista();
        let keys = console.derive().unwrap();
        let engine = &mut console.engine;
        let slot = keys.load_master_key(engine, CURRENT);
        assert_eq!(slot, Ok(key_slots::BOOTLOADER_MASTER));
        let error = Err(Error::UnknownKeyGeneration(COUNT));
        assert_eq!(keys.load_master_key(engine, COUNT), error);
        assert_eq!(keys.load_device_master_key(engine, COUNT), error);
        let mut console = TestConsole::erista();
        console.console.device_unique_key_generation = COUNT as u32 + 1;
        assert_eq!(console.derive().err(), error.err());
    }
}
