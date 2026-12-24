// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Keys and encryption for the normal world, which never sees a key itself.

use core::fmt;

use ams_common::TargetFirmware;
use ams_exo_boot::{key_generation, key_slots};
use ams_exo_se::{AesBlock, AesKeySlot, KeySize, Output as EngineOutput};
use ams_exo_soc::fuse::{PatchVersion, SocType};
use ams_util::{KIB, MIB};
use bytemuck::{Pod, Zeroable};

use super::operation::{Output, Step};
use super::{Arguments, CallError, ensure};
use crate::Monitor;
use crate::platform::Platform;

const MAX_CMAC_SIZE: usize = KIB;

/// The lists for the engine must be at the start of DRAM, where only the
/// system module for encryption has memory.
const DEVICE_LISTS_START: u32 = 0x8000_0000;
const DEVICE_LISTS_END: u32 = DEVICE_LISTS_START + 4 * MIB as u32 - 2 * KIB as u32;
const DEVICE_LIST_SIZE: u32 = 12;

/// Keys and key sources for calls.
///
/// They belong to Nintendo, so they are an input of the build. The layout is
/// the order of the constants in `secmon_smc_aes.cpp` in upstream.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct CallKeys {
    /// In the order of [`SealKey`].
    seal_key_sources: [AesBlock; SealKey::COUNT],
    /// In the order of [`KeyType`].
    key_type_sources: [AesBlock; KeyType::COUNT],
    /// In the order of [`SealKey`].
    seal_key_masks: [AesBlock; SealKey::COUNT],
    calibration_key_source: AesBlock,
    /// In the order of [`EsKeyType`].
    es_common_key_sources: [AesBlock; EsKeyType::COUNT],
    es_seal_key_source: AesBlock,
    secure_data_source: AesBlock,
    secure_data_counters: [AesBlock; 3],
    secure_data_tweaks: [AesBlock; 3],
}

impl fmt::Debug for CallKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallKeys").finish_non_exhaustive()
    }
}

/// What an access key is for.
#[derive(Clone, Copy, Debug)]
pub(super) enum SealKey {
    LoadAesKey,
    DecryptDeviceUniqueData,
    ImportLotusKey,
    ImportEsDeviceKey,
    ReencryptDeviceUniqueData,
    ImportSslKey,
    ImportEsClientCertKey,
}

impl SealKey {
    const COUNT: usize = 7;

    const fn from_bits(bits: u32) -> Option<Self> {
        Some(match bits {
            0 => Self::LoadAesKey,
            1 => Self::DecryptDeviceUniqueData,
            2 => Self::ImportLotusKey,
            3 => Self::ImportEsDeviceKey,
            4 => Self::ReencryptDeviceUniqueData,
            5 => Self::ImportSslKey,
            6 => Self::ImportEsClientCertKey,
            _ => return None,
        })
    }
}

/// In which systems a key is available.
#[derive(Clone, Copy, Debug)]
enum KeyType {
    Default,
    NormalOnly,
    RecoveryOnly,
    NormalAndRecovery,
}

impl KeyType {
    const COUNT: usize = 4;

    const fn from_bits(bits: u32) -> Option<Self> {
        Some(match bits {
            0 => Self::Default,
            1 => Self::NormalOnly,
            2 => Self::RecoveryOnly,
            3 => Self::NormalAndRecovery,
            _ => return None,
        })
    }
}

/// The common keys of the system module for tickets.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "EsCommonKeyType")]
pub(crate) enum EsKeyType {
    TitleKey,
    ArchiveKey,
    Unknown2,
}

impl EsKeyType {
    const COUNT: usize = 3;

    pub const fn from_bits(bits: u32) -> Option<Self> {
        Some(match bits {
            0 => Self::TitleKey,
            1 => Self::ArchiveKey,
            2 => Self::Unknown2,
            _ => return None,
        })
    }
}

/// Keys that the first consoles compute from a secret in the engine.
#[derive(Clone, Copy, Debug)]
enum SecureData {
    Calibration,
    SafeMode,
    UserSystem,
}

/// Calls count key generations from one. Zero also stands for the first.
pub(super) fn key_generation(argument: u64) -> usize {
    (argument as i32).saturating_sub(1).max(0) as usize
}

/// Returns a slot for the normal world.
fn user_slot(argument: u64) -> Result<AesKeySlot, CallError> {
    key_slots::user_slot((argument as u32).into()).ok_or(CallError::InvalidArgument)
}

impl<P: Platform> Monitor<P> {
    #[doc(alias = "GetKeyGeneration")]
    fn current_key_generation(&self) -> usize {
        self.context.secmon.key_generation as usize
    }

    pub(super) fn ensure_known_generation(&self, generation: usize) -> Result<(), CallError> {
        let is_known = key_generation::is_valid(generation);
        ensure(
            is_known && generation <= self.current_key_generation(),
            CallError::InvalidArgument,
        )
    }

    /// Returns the slot with a master key.
    fn prepare_master_key(&mut self, generation: usize) -> AesKeySlot {
        if generation == self.current_key_generation() {
            return key_slots::MASTER;
        }
        self.load_master_key(key_slots::SMC, generation);
        key_slots::SMC
    }

    /// Returns the slot with a master key for this console.
    fn prepare_device_master_key(&mut self, generation: usize) -> AesKeySlot {
        let is_erista = self.context.secmon.soc_type() == SocType::Erista;
        if generation == key_generation::V1_0_0 && is_erista {
            return key_slots::DEVICE;
        }
        if generation == self.current_key_generation() {
            return key_slots::DEVICE_MASTER;
        }
        self.load_device_master_key(key_slots::SMC, generation);
        key_slots::SMC
    }

    /// Decrypts a key into a slot.
    fn unwrap_key(&mut self, slot: AesKeySlot, key_encryption_key: AesKeySlot, key: &AesBlock) {
        let engine = &mut self.devices.engine;
        engine.set_encrypted_aes_key(slot, key_encryption_key, KeySize::Bits128, key);
    }

    /// Loads the key that encrypts access keys. It is new after each boot.
    fn load_seal_key(&mut self, source: &AesBlock) {
        self.unwrap_key(key_slots::SMC, key_slots::RANDOM_FOR_USER_WRAP, source);
    }

    /// Loads the key that an access key and a key source stand for.
    #[doc(alias = "PrepareDeviceUniqueDataKey")]
    pub(super) fn load_access_key(
        &mut self,
        seal_key: SealKey,
        access_key: &AesBlock,
        key_source: &AesBlock,
        slot: AesKeySlot,
    ) {
        self.load_seal_key(&self.keys.seal_key_sources[seal_key as usize]);
        self.unwrap_key(key_slots::SMC, key_slots::SMC, access_key);
        self.unwrap_key(slot, key_slots::SMC, key_source);
    }

    fn encrypt_with_smc_key(&mut self, block: &AesBlock) -> AesBlock {
        let engine = &mut self.devices.engine;
        engine.encrypt_aes_block(key_slots::SMC, KeySize::Bits128, block)
    }

    fn decrypt_with_smc_key(&mut self, block: &AesBlock) -> AesBlock {
        let engine = &mut self.devices.engine;
        engine.decrypt_aes128_block(key_slots::SMC, block)
    }

    pub(super) fn generate_aes_kek(&mut self, arguments: &mut Arguments) -> Result<(), CallError> {
        let kek_source = arguments.bytes(1);
        let generation = key_generation(arguments.0[3]);
        let option = arguments.0[4] as u32;
        let is_device_unique = option & 1 != 0;
        let key_type = KeyType::from_bits(option >> 1 & 0xF);
        let seal_key = SealKey::from_bits(option >> 5 & 0b111);

        ensure(option >> 8 == 0, CallError::InvalidArgument)?;
        if is_device_unique {
            let is_valid = key_generation::is_valid_for_device_unique_keys(generation);
            ensure(is_valid, CallError::InvalidArgument)?;
        } else {
            self.ensure_known_generation(generation)?;
        }
        let key_type = key_type.ok_or(CallError::InvalidArgument)?;
        let seal_key = seal_key.ok_or(CallError::InvalidArgument)?;
        let is_available = match key_type {
            KeyType::NormalOnly => !self.is_recovery_boot(),
            KeyType::RecoveryOnly => self.is_recovery_boot(),
            KeyType::Default | KeyType::NormalAndRecovery => true,
        };
        ensure(is_available, CallError::InvalidArgument)?;

        let keys = self.keys;
        let type_source = keys.key_type_sources[key_type as usize];
        let mask = keys.seal_key_masks[seal_key as usize];
        let static_source: AesBlock =
            core::array::from_fn(|index| type_source[index] ^ mask[index]);
        let slot = match is_device_unique {
            true => self.prepare_device_master_key(generation),
            false => self.prepare_master_key(generation),
        };
        self.unwrap_key(key_slots::SMC, slot, &static_source);
        let mut key = self.decrypt_with_smc_key(&kek_source);
        self.load_seal_key(&keys.seal_key_sources[seal_key as usize]);
        let access_key = self.encrypt_with_smc_key(&key);
        ams_crypto::clear(&mut key);
        arguments.set_output(&access_key);
        Ok(())
    }

    pub(super) fn load_aes_key(&mut self, arguments: &mut Arguments) -> Result<(), CallError> {
        let slot = user_slot(arguments.0[1])?;
        let access_key = arguments.bytes(2);
        let key_source = arguments.bytes(4);
        self.load_access_key(SealKey::LoadAesKey, &access_key, &key_source, slot);
        Ok(())
    }

    /// Starts to encrypt or decrypt memory of the normal world.
    pub(super) fn compute_aes(&mut self, arguments: &Arguments) -> Result<(), CallError> {
        let option = arguments.0[1] as u32;
        let iv = arguments.bytes(2);
        let [input, output, size] = [4, 5, 6].map(|index: usize| arguments.0[index] as u32);
        let slot = user_slot((option & 0b111).into())?;
        let is_list =
            |address| (DEVICE_LISTS_START..=DEVICE_LISTS_END - DEVICE_LIST_SIZE).contains(&address);
        // Without data, the operation never ends.
        let is_valid = size.is_multiple_of(16) && is_list(input) && is_list(output);
        ensure(is_valid, CallError::InvalidArgument)?;

        let input = self.platform.device_list(input);
        let output = self.platform.device_list(output);
        let engine = &mut self.devices.engine;
        let size = size as usize;
        self.operation.output = Output::None;
        self.operation.step = Step::Aes;
        match option >> 4 & 0b11 {
            0 => engine.start_encrypt_aes128_cbc(slot, output, input, size, &iv),
            1 => engine.start_decrypt_aes128_cbc(slot, output, input, size, &iv),
            2 => engine.start_aes128_ctr(slot, output, input, size, &iv),
            _ => return Err(CallError::NotSupported),
        }
        Ok(())
    }

    /// Returns a key for the calibration partition.
    pub(super) fn generate_specific_aes_key(
        &mut self,
        arguments: &mut Arguments,
    ) -> Result<(), CallError> {
        let key_source = arguments.bytes(1);
        let generation = match self.target_firmware() >= TargetFirmware::V4_0_0 {
            true => key_generation(arguments.0[3]),
            false => key_generation::V1_0_0,
        };
        let which = arguments.0[4] as u32;
        let is_valid = key_generation::is_valid(generation) && which < 2;
        ensure(is_valid, CallError::InvalidArgument)?;

        let key = if self.devices.fuses.patch_version().0 >= PatchVersion::ODNX02A2.0 {
            let slot = self.prepare_device_master_key(generation);
            self.unwrap_key(key_slots::SMC, slot, &self.keys.calibration_key_source);
            self.decrypt_with_smc_key(&key_source)
        } else {
            let mut key = self.compute_secure_data(SecureData::Calibration);
            if which == 1 {
                let tweak = &self.keys.secure_data_tweaks[SecureData::Calibration as usize];
                for (byte, tweak) in key.iter_mut().zip(tweak) {
                    *byte ^= tweak;
                }
            }
            key
        };
        arguments.set_output(&key);
        Ok(())
    }

    #[doc(alias = "GetSecureDataImpl")]
    fn compute_secure_data(&mut self, which: SecureData) -> AesBlock {
        let mut output = [0; 16];
        let data = EngineOutput::To {
            output: &mut output,
            input: &self.keys.secure_data_source,
        };
        let counter = &self.keys.secure_data_counters[which as usize];
        self.devices
            .engine
            .aes128_ctr(key_slots::DEVICE, data, counter);
        output
    }

    pub(super) fn get_secure_data(&mut self, arguments: &mut Arguments) -> Result<(), CallError> {
        let is_supported = self.devices.fuses.patch_version().0 < PatchVersion::ODNX02A2.0;
        ensure(is_supported, CallError::NotSupported)?;
        let which = match arguments.0[1] as u32 {
            0 => SecureData::Calibration,
            1 => SecureData::SafeMode,
            // Two partitions have the same key.
            2 | 3 => SecureData::UserSystem,
            _ => return Err(CallError::NotSupported),
        };
        let data = self.compute_secure_data(which);
        arguments.set_output(&data);
        Ok(())
    }

    #[inline(never)]
    pub(super) fn compute_cmac(&mut self, arguments: &mut Arguments) -> Result<(), CallError> {
        let [_, slot, address, size, ..] = arguments.0;
        let slot = user_slot(slot)?;
        ensure(size <= MAX_CMAC_SIZE as u64, CallError::InvalidArgument)?;
        let mut buffer = [0; MAX_CMAC_SIZE];
        let data = &mut buffer[..size as usize];
        let page = self.user_page(address)?;
        self.read_user(page, address, data)?;
        let mac = self.devices.engine.aes_cmac(slot, KeySize::Bits128, data);
        arguments.set_output(&mac);
        Ok(())
    }

    pub(super) fn load_prepared_aes_key(
        &mut self,
        arguments: &mut Arguments,
    ) -> Result<(), CallError> {
        let slot = user_slot(arguments.0[1])?;
        let access_key = arguments.bytes(2);
        self.load_seal_key(&self.keys.es_seal_key_source);
        self.unwrap_key(slot, key_slots::SMC, &access_key);
        Ok(())
    }

    pub(super) fn prepare_es_common_title_key(
        &mut self,
        arguments: &mut Arguments,
    ) -> Result<(), CallError> {
        let key_source = arguments.bytes(1);
        let generation = match self.target_firmware() >= TargetFirmware::V3_0_0 {
            true => key_generation(arguments.0[3]),
            false => key_generation::V1_0_0,
        };
        self.ensure_known_generation(generation)?;
        let access_key = self.prepare_es_key(&key_source, EsKeyType::TitleKey, generation);
        arguments.set_output(&access_key);
        Ok(())
    }

    /// Decrypts a key of a ticket and returns an access key for it.
    #[doc(alias = "DecryptWithEsCommonKey")]
    #[doc(alias = "PrepareEsAesKey")]
    pub(super) fn prepare_es_key(
        &mut self,
        key_source: &AesBlock,
        key_type: EsKeyType,
        generation: usize,
    ) -> AesBlock {
        let slot = self.prepare_master_key(generation);
        let common_key_source = &self.keys.es_common_key_sources[key_type as usize];
        self.unwrap_key(key_slots::SMC, slot, common_key_source);
        let mut key = self.decrypt_with_smc_key(key_source);
        self.load_seal_key(&self.keys.es_seal_key_source);
        let access_key = self.encrypt_with_smc_key(&key);
        ams_crypto::clear(&mut key);
        access_key
    }
}

#[cfg(test)]
impl CallKeys {
    /// Keys that nothing uses outside of the tests.
    pub fn for_tests() -> Self {
        let mut keys = Self::zeroed();
        let blocks: &mut [AesBlock] = bytemuck::cast_slice_mut(core::slice::from_mut(&mut keys));
        for (index, block) in blocks.iter_mut().enumerate() {
            *block = core::array::from_fn(|byte| (index * 16 + byte) as u8 ^ 0x5A);
        }
        keys
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_boot::BootloaderAttributes;
    use ams_exo_soc::fuse::HardwareType;

    use super::*;
    use crate::testing::{Setup, decrypt, encrypt, encrypt_ctr};

    const USER_WRAP: [u8; 16] = [0x91; 16];
    const MASTER: [u8; 16] = [0x92; 16];
    const OLD_MASTER: [u8; 16] = [0x93; 16];
    const DEVICE: [u8; 16] = [0x94; 16];
    const DEVICE_MASTER: [u8; 16] = [0x95; 16];
    const SOURCE: [u8; 16] = *b"key source 12345";

    fn setup() -> Setup {
        setup_with(HardwareType::Icosa, TargetFirmware::CURRENT)
    }

    fn setup_with(hardware: HardwareType, target: TargetFirmware) -> Setup {
        let mut setup = Setup::new(hardware, target);
        let engine = &setup.engine;
        engine.set_aes_key(key_slots::RANDOM_FOR_USER_WRAP.index(), &USER_WRAP);
        engine.set_aes_key(key_slots::RANDOM_FOR_KEY_STORAGE_WRAP.index(), &[0x90; 16]);
        engine.set_aes_key(key_slots::MASTER.index(), &MASTER);
        engine.set_aes_key(key_slots::DEVICE.index(), &DEVICE);
        engine.set_aes_key(key_slots::DEVICE_MASTER.index(), &DEVICE_MASTER);
        let generation = key_generation::CURRENT;
        setup.monitor.context.secmon.key_generation = generation as u32;
        setup.monitor.set_master_key(3, &OLD_MASTER);
        setup.monitor.set_device_master_key(5, &OLD_MASTER);
        setup.monitor.platform.core = 3;
        setup
    }

    fn call(setup: &mut Setup, arguments: [u64; 8]) -> (u64, [u8; 16]) {
        let mut arguments = Arguments(arguments);
        assert_eq!(setup.monitor.handle_call(0, &mut arguments), None);
        assert!(!setup.monitor.is_engine_locked);
        (arguments.0[0], arguments.bytes(1))
    }

    fn words(block: &[u8; 16]) -> [u64; 2] {
        [0, 8].map(|start: usize| u64::from_le_bytes(*block[start..].first_chunk().unwrap()))
    }

    fn generate_kek(setup: &mut Setup, generation: u64, option: u64) -> (u64, [u8; 16]) {
        let [low, high] = words(&SOURCE);
        call(setup, [0xC300_0007, low, high, generation, option, 0, 0, 0])
    }

    fn expected_access_key(master: &[u8; 16], key_type: usize, seal_key: usize) -> [u8; 16] {
        let keys = CallKeys::for_tests();
        let source = core::array::from_fn(|index| {
            keys.key_type_sources[key_type][index] ^ keys.seal_key_masks[seal_key][index]
        });
        let key = decrypt(&decrypt(master, &source), &SOURCE);
        let seal_key = decrypt(&USER_WRAP, &keys.seal_key_sources[seal_key]);
        encrypt(&seal_key, &key)
    }

    #[test]
    fn makes_access_keys() {
        let mut setup = setup();
        let current = key_generation::CURRENT as u64 + 1;
        let cases = [
            (current, 0, &MASTER, 0, 0),
            (4, 3 << 1 | 6 << 5, &OLD_MASTER, 3, 6),
            (current, 1 | 1 << 5, &DEVICE_MASTER, 0, 1),
            (6, 1 | 1 << 1 | 2 << 5, &OLD_MASTER, 1, 2),
            (0, 1, &DEVICE, 0, 0),
        ];
        for (generation, option, master, key_type, seal_key) in cases {
            let (result, access_key) = generate_kek(&mut setup, generation, option);
            assert_eq!(result, 0);
            assert_eq!(access_key, expected_access_key(master, key_type, seal_key));
        }
    }

    #[test]
    fn checks_the_options_of_access_keys() {
        let mut setup = setup();
        let current = key_generation::CURRENT as u64 + 1;
        let invalid = [
            (current + 1, 0),
            (1, 1 << 8),
            (1, 4 << 1),
            (1, 7 << 5),
            // Only recovery has this type of key.
            (1, 2 << 1),
            // There was no new key for consoles in these versions.
            (2, 1),
            (3, 1),
            (current + 1, 1),
        ];
        for (generation, option) in invalid {
            assert_eq!(generate_kek(&mut setup, generation, option).0, 2);
        }
        setup.monitor.context.secmon.key_generation = 3;
        assert_eq!(generate_kek(&mut setup, 5, 0).0, 2);

        setup.monitor.bct.bootloader_attributes = BootloaderAttributes::RECOVERY_BOOT;
        assert_eq!(generate_kek(&mut setup, 4, 2 << 1).0, 0);
        assert_eq!(generate_kek(&mut setup, 4, 1 << 1).0, 2);
    }

    #[test]
    fn loads_keys_for_the_user() {
        let mut setup = setup();
        let keys = CallKeys::for_tests();
        let [low, high] = words(&[7; 16]);
        let [source_low, source_high] = words(&SOURCE);
        let load = [0xC300_0008, 5, low, high, source_low, source_high, 0, 0];
        assert_eq!(call(&mut setup, load).0, 0);
        let seal_key = decrypt(&USER_WRAP, &keys.seal_key_sources[0]);
        let key = decrypt(&decrypt(&seal_key, &[7; 16]), &SOURCE);
        assert_eq!(setup.engine.aes_slot(5).key[..16], key);

        for slot in [6, 13, u64::MAX] {
            let load = [0xC300_0008, slot, low, high, source_low, source_high, 0, 0];
            assert_eq!(call(&mut setup, load).0, 2);
        }
    }

    #[test]
    fn prepares_title_keys() {
        let mut setup = setup();
        let keys = CallKeys::for_tests();
        let [low, high] = words(&SOURCE);
        let (result, access_key) = call(&mut setup, [0xC300_0012, low, high, 4, 0, 0, 0, 0]);
        assert_eq!(result, 0);
        let common_key = decrypt(&OLD_MASTER, &keys.es_common_key_sources[0]);
        let seal_key = decrypt(&USER_WRAP, &keys.es_seal_key_source);
        let key = decrypt(&common_key, &SOURCE);
        assert_eq!(access_key, encrypt(&seal_key, &key));

        let [low, high] = words(&access_key);
        let load = [0xC300_0011, 1, low, high, 0, 0, 0, 0];
        assert_eq!(call(&mut setup, load).0, 0);
        assert_eq!(setup.engine.aes_slot(1).key[..16], key);
    }

    #[test]
    fn calibration_keys_depend_on_the_boot_rom() {
        let keys = CallKeys::for_tests();
        let [low, high] = words(&SOURCE);
        let mut old = setup();
        let mut data = keys.secure_data_source;
        encrypt_ctr(&DEVICE, &keys.secure_data_counters[0], &mut data);
        let generate = |which| [0xC300_000A, low, high, 1, which, 0, 0, 0];
        assert_eq!(call(&mut old, generate(0)), (0, data));
        let tweaked = core::array::from_fn(|index| data[index] ^ keys.secure_data_tweaks[0][index]);
        assert_eq!(call(&mut old, generate(1)), (0, tweaked));
        assert_eq!(call(&mut old, generate(2)).0, 2);
        assert_eq!(call(&mut old, [0x6789_1234, 0, 0, 0, 0, 0, 0, 0]).1, data);
        assert_eq!(call(&mut old, [0x6789_1234, 4, 0, 0, 0, 0, 0, 0]).0, 1);

        let mut new = setup_with(HardwareType::Iowa, TargetFirmware::CURRENT);
        let (result, key) = call(&mut new, [0xC300_000A, low, high, 6, 0, 0, 0, 0]);
        assert_eq!(result, 0);
        let key_encryption_key = decrypt(&OLD_MASTER, &keys.calibration_key_source);
        assert_eq!(key, decrypt(&key_encryption_key, &SOURCE));
        assert_eq!(call(&mut new, [0x6789_1234, 0, 0, 0, 0, 0, 0, 0]).0, 1);
    }

    #[test]
    fn computes_macs() {
        let mut setup = setup();
        // The second example of RFC 4493.
        let key = 0x2B7E1516_28AED2A6_ABF71588_09CF4F3Cu128.to_be_bytes();
        let message = 0x6BC1BEE2_2E409F96_E93D7E11_7393172Au128.to_be_bytes();
        let mac = 0x070A16B4_6B4D4144_F79BDD9D_D04A287Cu128.to_be_bytes();
        setup.engine.set_aes_key(2, &key);
        let mut page = vec![0; 0x1000];
        page[0xFF0..].copy_from_slice(&message);
        setup.pages.borrow_mut().insert(0x8123_4000, page);
        let compute = |slot, address, size| [0xC300_040B, slot, address, size, 0, 0, 0, 0];
        assert_eq!(call(&mut setup, compute(2, 0x8123_4FF0, 16)), (0, mac));
        assert_eq!(call(&mut setup, compute(6, 0x8123_4FF0, 16)).0, 2);
        assert_eq!(call(&mut setup, compute(2, 0x8123_4FF0, 17)).0, 2);
        assert_eq!(call(&mut setup, compute(2, 0x8123_4000, 0x401)).0, 2);
    }

    const LIST: u32 = 0x8000_1000;

    fn start(setup: &mut Setup, option: u64, input: u32, output: u32, size: u64) -> Arguments {
        let [low, high] = words(&[3; 16]);
        let input = input.into();
        let output = output.into();
        let mut arguments = Arguments([0xC300_0009, option, low, high, input, output, size, 0]);
        assert_eq!(setup.monitor.handle_call(0, &mut arguments), None);
        arguments
    }

    #[test]
    fn encrypts_memory_of_the_normal_world() {
        let mut setup = setup();
        setup.engine.set_aes_key(4, &[8; 16]);
        let mut data: [u8; 32] = core::array::from_fn(|index| index as u8);
        for (list, buffer) in [(LIST, 0x9000_0000u32), (LIST + 12, 0x9000_1000)] {
            let entry = [0, buffer, 32];
            setup.memory.write(list, bytemuck::cast_slice(&entry));
        }
        setup.memory.write(0x9000_0000, &data);
        let mut result = start(&mut setup, 4 | 2 << 4, LIST, LIST + 12, 32);
        assert_eq!(result.0[0], 0);
        assert!(setup.monitor.is_engine_locked);
        assert_eq!(setup.saved_pending_interrupts(), []);

        setup.raise_interrupt(3, 90);
        assert_eq!(setup.monitor.handle_interrupt(), None);
        assert_eq!(setup.saved_pending_interrupts(), [44]);
        encrypt_ctr(&[8; 16], &[3; 16], &mut data);
        assert_eq!(setup.memory.read(0x9000_1000, 32), data);

        result.0[0] = 0xC300_0003;
        assert_eq!(setup.monitor.handle_call(0, &mut result), None);
        assert_eq!(result.0[..2], [0, 0]);
        assert!(!setup.monitor.is_engine_locked);
    }

    #[test]
    fn checks_the_lists_for_the_engine() {
        let mut setup = setup();
        let last = 0x803F_F800 - 12;
        let cases = [
            (0, LIST, LIST, 24, 2),
            (0, LIST - 0x1001, LIST, 16, 2),
            (0, LIST, last + 1, 16, 2),
            (6, LIST, last, 16, 2),
            (3 << 4, LIST, last, 16, 1),
        ];
        for (option, input, output, size, result) in cases {
            assert_eq!(start(&mut setup, option, input, output, size).0[0], result);
            assert!(!setup.monitor.is_engine_locked);
        }
    }

    #[test]
    fn an_operation_without_data_never_ends() {
        let mut setup = setup();
        let mut arguments = start(&mut setup, 0, LIST, LIST, 0);
        assert_eq!(arguments.0[0], 0);
        assert!(setup.monitor.is_engine_locked);
        arguments.0[0] = 0xC300_0003;
        assert_eq!(setup.monitor.handle_call(0, &mut arguments), None);
        assert_eq!(arguments.0[..2], [0, 3]);
    }
}
