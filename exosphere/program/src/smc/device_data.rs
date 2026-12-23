// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Data that belongs to one console, such as its private keys.
//!
//! The format is an IV, the encrypted content and a MAC. The content ends with
//! padding and the id of the console. The oldest format has no MAC, and nobody
//! checks its id.

use ams_common::TargetFirmware;
use ams_crypto::constant_time_eq;
use ams_exo_boot::key_slots;
use ams_exo_se::{AesBlock, KeySize, Output, RSA_SIZE};
use ams_exo_soc::fuse::PatchVersion;

use super::aes::SealKey;
use super::{Arguments, CallError, ensure};
use crate::Monitor;
use crate::key_storage::ImportRsaKey;
use crate::platform::Platform;

const IV_SIZE: usize = 16;
const MAC_SIZE: usize = 16;
const PADDING_SIZE: usize = 8;
const DEVICE_ID_SIZE: usize = 8;
#[doc(alias = "DeviceUniqueDataOuterMetaSize")]
const OUTER_META_SIZE: usize = IV_SIZE + MAC_SIZE;
#[doc(alias = "DeviceUniqueDataInnerMetaSize")]
const INNER_META_SIZE: usize = PADDING_SIZE + DEVICE_ID_SIZE;
#[doc(alias = "DeviceUniqueDataTotalMetaSize")]
const TOTAL_META_SIZE: usize = OUTER_META_SIZE + INNER_META_SIZE;

#[doc(alias = "DeviceUniqueDataSizeMin")]
const MIN_SIZE: usize = 0x130;
#[doc(alias = "DeviceUniqueDataSizeMax")]
const MAX_SIZE: usize = 0x240;

/// The part of the id that the fuses have.
#[doc(alias = "GetDeviceIdLow")]
const DEVICE_ID_MASK: u64 = u64::MAX >> 8;

/// What the monitor does with the content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "DeviceUniqueData")]
enum Mode {
    /// The normal world gets it.
    Decrypt,
    ImportLotusKey,
    ImportEsDeviceKey,
    ImportSslKey,
    ImportEsClientCertKey,
}

impl Mode {
    const fn from_bits(bits: u32) -> Option<Self> {
        Some(match bits {
            0 => Self::Decrypt,
            1 => Self::ImportLotusKey,
            2 => Self::ImportEsDeviceKey,
            3 => Self::ImportSslKey,
            4 => Self::ImportEsClientCertKey,
            _ => return None,
        })
    }

    #[doc(alias = "DeviceUniqueDataToSealKey")]
    const fn seal_key(self) -> SealKey {
        match self {
            Self::Decrypt => SealKey::DecryptDeviceUniqueData,
            Self::ImportLotusKey => SealKey::ImportLotusKey,
            Self::ImportEsDeviceKey => SealKey::ImportEsDeviceKey,
            Self::ImportSslKey => SealKey::ImportSslKey,
            Self::ImportEsClientCertKey => SealKey::ImportEsClientCertKey,
        }
    }
}

/// The two values that a key for device unique data is made from.
struct KeyPair {
    access_key: AesBlock,
    key_source: AesBlock,
}

impl KeyPair {
    const EMPTY: Self = Self {
        access_key: [0; 16],
        key_source: [0; 16],
    };

    fn from_arguments(arguments: &Arguments) -> Self {
        Self {
            access_key: arguments.bytes(1),
            key_source: arguments.bytes(6),
        }
    }
}

/// A buffer for secrets, which are gone when nothing uses it anymore.
struct WorkBuffer([u8; MAX_SIZE]);

impl Drop for WorkBuffer {
    fn drop(&mut self) {
        ams_crypto::clear(&mut self.0);
    }
}

/// Hashes blocks with the GHASH function of the Galois counter mode.
///
/// `ams-crypto` has a faster one, but its table is too large for the stacks
/// here.
fn ghash(hash_key: u128, blocks: impl Iterator<Item = u128>) -> u128 {
    const POLYNOMIAL: u128 = 0xE1 << 120;
    let mask = |bit: u128| 0u128.wrapping_sub(bit & 1);
    blocks.fold(0, |hash, block| {
        let factor = hash ^ block;
        let mut power = hash_key;
        let mut product = 0;
        for bit in (0..u128::BITS).rev() {
            product ^= power & mask(factor >> bit);
            power = power >> 1 ^ POLYNOMIAL & mask(power);
        }
        product
    })
}

/// Splits the low bits of an option from the rest, which must be zero.
fn option_bits(argument: u64) -> Result<u32, CallError> {
    let option = argument as u32;
    ensure(option >> 3 == 0, CallError::InvalidArgument)?;
    Ok(option)
}

impl<P: Platform> Monitor<P> {
    #[doc(alias = "ValidateDeviceUniqueDataSize")]
    #[doc(alias = "GetDiscountedMinimumDeviceUniqueDataSize")]
    fn check_device_data_size(
        &self,
        mode: Mode,
        size: u64,
        is_device_unique: bool,
    ) -> Result<usize, CallError> {
        let missing_size = if is_device_unique {
            0
        } else {
            let patch_version = self.devices.fuses.patch_version();
            ensure(
                patch_version.0 < PatchVersion::ODNX02A2.0,
                CallError::InvalidArgument,
            )?;
            TOTAL_META_SIZE - IV_SIZE
        };
        let min_size = match mode {
            Mode::Decrypt => TOTAL_META_SIZE + 1,
            _ => MIN_SIZE,
        };
        let sizes = (min_size - missing_size) as u64..=MAX_SIZE as u64;
        ensure(sizes.contains(&size), CallError::InvalidArgument)?;
        Ok(size as usize)
    }

    /// Returns the MAC of the content, for the key in the slot for calls.
    #[doc(alias = "ComputeGmac")]
    fn device_data_mac(&mut self, content: &[u8], iv: &AesBlock) -> AesBlock {
        let mut encrypt = |block: u128| {
            let engine = &mut self.devices.engine;
            let block = block.to_be_bytes();
            u128::from_be_bytes(engine.encrypt_aes_block(key_slots::SMC, KeySize::Bits128, &block))
        };
        let hash_key = encrypt(0);
        let counter = ghash(
            hash_key,
            [u128::from_be_bytes(*iv), 8 * IV_SIZE as u128].into_iter(),
        );
        // The content only gets a MAC here, so it counts as additional data.
        let blocks = content.chunks(16).map(|chunk| {
            let mut block = [0; 16];
            block[..chunk.len()].copy_from_slice(chunk);
            u128::from_be_bytes(block)
        });
        let size = (8 * content.len() as u128) << 64;
        let hash = ghash(hash_key, blocks.chain([size]));
        (hash ^ encrypt(counter)).to_be_bytes()
    }

    /// Decrypts data and moves its content to the start of the buffer. Returns
    /// the highest byte of the id, which is not in the fuses.
    ///
    /// Fails if the data is damaged or if it belongs to another console.
    #[doc(alias = "DecryptDeviceUniqueData")]
    fn open_device_data(
        &mut self,
        seal_key: SealKey,
        keys: &KeyPair,
        data: &mut [u8],
        is_device_unique: bool,
    ) -> Result<u8, CallError> {
        let content_size = match is_device_unique {
            true => data.len() - OUTER_META_SIZE,
            false => data.len() - IV_SIZE,
        };
        let iv: AesBlock = *data.first_chunk().unwrap();
        let mac: Option<AesBlock> = data[IV_SIZE + content_size..].first_chunk().copied();
        data.copy_within(IV_SIZE..IV_SIZE + content_size, 0);
        let content = &mut data[..content_size];

        self.load_access_key(seal_key, &keys.access_key, &keys.key_source, key_slots::SMC);
        self.devices
            .engine
            .aes128_ctr(key_slots::SMC, Output::InPlace(content), &iv);
        let Some(mac) = mac else {
            return Ok(0);
        };

        let mut expected_mac = self.device_data_mac(content, &iv);
        let is_valid = constant_time_eq(&mac, &expected_mac);
        ams_crypto::clear(&mut expected_mac);
        ensure(is_valid, CallError::InvalidArgument)?;
        let device_id = u64::from_be_bytes(*content.last_chunk().unwrap());
        let is_valid = device_id & DEVICE_ID_MASK == self.devices.fuses.device_id();
        ensure(is_valid, CallError::InvalidArgument)?;
        Ok((device_id >> 56) as u8)
    }

    /// Encrypts the content at the start of the buffer. The rest of the buffer
    /// must have the size of what the format adds.
    #[doc(alias = "EncryptDeviceUniqueData")]
    fn seal_device_data(
        &mut self,
        seal_key: SealKey,
        keys: &KeyPair,
        data: &mut [u8],
        device_id_high: u8,
    ) {
        let mut iv: AesBlock = [0; IV_SIZE];
        self.devices.engine.random_bytes(&mut iv);
        let size = data.len() - TOTAL_META_SIZE;
        data.copy_within(..size, IV_SIZE);
        data[..IV_SIZE].copy_from_slice(&iv);
        let (content, mac) = data[IV_SIZE..].split_at_mut(size + INNER_META_SIZE);
        let (padding, device_id) = content[size..].split_at_mut(PADDING_SIZE);
        padding.fill(0);
        let id = u64::from(device_id_high) << 56 | self.devices.fuses.device_id();
        device_id.copy_from_slice(&id.to_be_bytes());

        self.load_access_key(seal_key, &keys.access_key, &keys.key_source, key_slots::SMC);
        mac.copy_from_slice(&self.device_data_mac(content, &iv));
        self.devices
            .engine
            .aes128_ctr(key_slots::SMC, Output::InPlace(content), &iv);
    }

    /// Decrypts data and then gives it to the normal world or stores the key
    /// that is in it.
    #[doc(alias = "DecryptDeviceUniqueDataImpl")]
    #[inline(never)]
    fn use_device_data(
        &mut self,
        arguments: &Arguments,
        mode: Mode,
        is_device_unique: bool,
    ) -> Result<(), CallError> {
        let [_, _, _, _, address, size, ..] = arguments.0;
        let size = self.check_device_data_size(mode, size, is_device_unique)?;
        let mut buffer = WorkBuffer([0; MAX_SIZE]);
        let page = self.user_page(address)?;
        self.read_user(page, address, &mut buffer.0[..size])?;
        let keys = KeyPair::from_arguments(arguments);
        let data = &mut buffer.0[..size];
        self.open_device_data(mode.seal_key(), &keys, data, is_device_unique)?;

        let (key, has_modulus) = match mode {
            Mode::Decrypt => return self.write_user(address, data),
            Mode::ImportLotusKey => (ImportRsaKey::Lotus, false),
            Mode::ImportEsDeviceKey => (ImportRsaKey::EsDrmCert, true),
            Mode::ImportSslKey => (ImportRsaKey::Ssl, false),
            Mode::ImportEsClientCertKey => (ImportRsaKey::EsClientCert, true),
        };
        let [exponent, modulus]: &[[u8; RSA_SIZE]; 2] =
            buffer.0.as_chunks().0.first_chunk().unwrap();
        self.import_rsa_exponent(key, exponent);
        if has_modulus {
            self.import_rsa_modulus(key, modulus);
            self.commit_rsa_modulus(key);
        }
        Ok(())
    }

    pub(super) fn decrypt_device_unique_data(
        &mut self,
        arguments: &mut Arguments,
    ) -> Result<(), CallError> {
        let option = option_bits(arguments.0[3])?;
        if self.target_firmware() < TargetFirmware::V5_0_0 {
            return self.use_device_data(arguments, Mode::Decrypt, option & 1 != 0);
        }
        let mode = Mode::from_bits(option).ok_or(CallError::InvalidArgument)?;
        self.use_device_data(arguments, mode, true)
    }

    /// Imports a key from before 5.0.0, whose size must be exact.
    fn import_legacy_key(
        &mut self,
        arguments: &Arguments,
        mode: Mode,
        key_size: usize,
    ) -> Result<(), CallError> {
        let is_device_unique = option_bits(arguments.0[3])? & 1 != 0;
        let meta_size = match is_device_unique {
            true => TOTAL_META_SIZE,
            false => IV_SIZE,
        };
        let is_valid = arguments.0[5] == (key_size + meta_size) as u64;
        ensure(is_valid, CallError::InvalidArgument)?;
        self.use_device_data(arguments, mode, is_device_unique)
    }

    pub(super) fn decrypt_and_import_es_device_key(
        &mut self,
        arguments: &mut Arguments,
    ) -> Result<(), CallError> {
        // The two numbers and the public exponent, in whole blocks.
        const KEY_SIZE: usize = (2 * RSA_SIZE + 4).next_multiple_of(16);
        self.import_legacy_key(arguments, Mode::ImportEsDeviceKey, KEY_SIZE)
    }

    pub(super) fn decrypt_and_import_lotus_key(
        &mut self,
        arguments: &mut Arguments,
    ) -> Result<(), CallError> {
        self.import_legacy_key(arguments, Mode::ImportLotusKey, RSA_SIZE)
    }

    /// Changes the key of data, so that another call can use it.
    #[inline(never)]
    pub(super) fn reencrypt_device_unique_data(
        &mut self,
        arguments: &mut Arguments,
    ) -> Result<(), CallError> {
        let [
            _,
            old_access_key,
            new_access_key,
            option,
            address,
            size,
            old_key_source,
            new_key_source,
        ] = arguments.0;
        let mode = Mode::from_bits(option_bits(option)?).ok_or(CallError::InvalidArgument)?;
        let size = self.check_device_data_size(mode, size, true)?;

        let mut buffer = WorkBuffer([0; MAX_SIZE]);
        let data = &mut buffer.0[..size];
        let page = self.user_page(address)?;
        self.read_user(page, address, data)?;
        let mut old_keys = KeyPair::EMPTY;
        let mut new_keys = KeyPair::EMPTY;
        for (address, key) in [
            (old_access_key, &mut old_keys.access_key),
            (new_access_key, &mut new_keys.access_key),
            (old_key_source, &mut old_keys.key_source),
            (new_key_source, &mut new_keys.key_source),
        ] {
            self.read_user(page, address, key)?;
        }

        let device_id_high =
            self.open_device_data(SealKey::ReencryptDeviceUniqueData, &old_keys, data, true)?;
        self.seal_device_data(mode.seal_key(), &new_keys, data, device_id_high);
        self.write_user(address, data)
    }
}

#[cfg(test)]
mod tests {
    use ams_crypto::{Aes128, Gcm};
    use ams_exo_boot::key_slots;
    use ams_exo_soc::fuse::HardwareType;

    use super::*;
    use crate::testing::Setup;

    const PAGE: u64 = 0x8000_2000;
    const KEYS: KeyPair = KeyPair {
        access_key: [0x21; 16],
        key_source: [0x22; 16],
    };
    const NEW_KEYS: KeyPair = KeyPair {
        access_key: [0x23; 16],
        key_source: [0x24; 16],
    };

    fn setup(target: TargetFirmware) -> Setup {
        let mut setup = Setup::new(HardwareType::Icosa, target);
        setup.monitor.platform.core = 3;
        setup.monitor.has_legacy_import_calls = target < TargetFirmware::V5_0_0;
        let slot = key_slots::RANDOM_FOR_USER_WRAP.index();
        setup.engine.set_aes_key(slot, &[0x20; 16]);
        setup
    }

    #[test]
    fn macs_are_those_of_gcm() {
        let mut setup = setup(TargetFirmware::V5_0_0);
        let key = [0x5E; 16];
        setup.engine.set_aes_key(key_slots::SMC.index(), &key);
        let iv = core::array::from_fn(|index| index as u8 * 9);
        for size in [0, 1, 16, 0x61, 0x130, 0x220] {
            let content = content(size);
            let gcm = Gcm::new(Aes128::new(&key));
            let mut mac = gcm.encrypt(&iv);
            mac.update_aad(&content);
            let actual = setup.monitor.device_data_mac(&content, &iv);
            assert_eq!(actual, mac.finish(), "{size:#x}");
        }
    }

    fn content(size: usize) -> Vec<u8> {
        (0..size).map(|index| (index / 3) as u8).collect()
    }

    /// Returns data with the given content for this console.
    fn seal(setup: &mut Setup, seal_key: SealKey, content: &[u8]) -> Vec<u8> {
        let mut data = content.to_vec();
        data.resize(content.len() + TOTAL_META_SIZE, 0);
        let monitor = &mut setup.monitor;
        monitor.seal_device_data(seal_key, &KEYS, &mut data, 0x57);
        data
    }

    fn store(setup: &Setup, data: &[u8]) {
        let mut page = data.to_vec();
        page.resize(0x1000, 0);
        for (offset, block) in [
            (0x800, KEYS.access_key),
            (0x810, NEW_KEYS.access_key),
            (0x820, KEYS.key_source),
            (0x830, NEW_KEYS.key_source),
        ] {
            page[offset..][..16].copy_from_slice(&block);
        }
        setup.pages.borrow_mut().insert(PAGE, page);
    }

    fn load(setup: &Setup, size: usize) -> Vec<u8> {
        setup.pages.borrow()[&PAGE][..size].to_vec()
    }

    fn call(setup: &mut Setup, id: u64, option: u64, size: usize) -> u64 {
        let mut arguments = Arguments([id, 0, 0, option, PAGE, size as u64, 0, 0]);
        let registers: &mut [u8] = bytemuck::cast_slice_mut(&mut arguments.0);
        registers[8..24].copy_from_slice(&KEYS.access_key);
        registers[48..].copy_from_slice(&KEYS.key_source);
        assert_eq!(setup.monitor.handle_call(0, &mut arguments), None);
        assert!(!setup.monitor.is_engine_locked);
        arguments.0[0]
    }

    const DECRYPT: u64 = 0xC300_100D;

    #[test]
    fn decrypts_data_of_this_console() {
        let mut setup = setup(TargetFirmware::CURRENT);
        let content = content(0x47);
        let data = seal(&mut setup, SealKey::DecryptDeviceUniqueData, &content);
        store(&setup, &data);
        assert_eq!(call(&mut setup, DECRYPT, 0, data.len()), 0);
        let output = load(&setup, data.len());
        assert_eq!(output[..content.len()], content);
        assert_eq!(output[content.len()..][..8], [0; 8]);
        assert_eq!(output[content.len() + 8], 0x57);
    }

    #[test]
    fn refuses_damaged_data() {
        let mut setup = setup(TargetFirmware::CURRENT);
        let data = seal(&mut setup, SealKey::DecryptDeviceUniqueData, &content(0x40));
        for index in [0, 0x20, 0x5F, 0x6F] {
            let mut data = data.clone();
            data[index] ^= 1;
            store(&setup, &data);
            assert_eq!(call(&mut setup, DECRYPT, 0, data.len()), 2);
            assert_eq!(load(&setup, data.len()), data);
        }
        store(&setup, &data);
        // The data is for another call.
        assert_eq!(call(&mut setup, DECRYPT, 1, data.len()), 2);
    }

    #[test]
    fn refuses_data_of_other_consoles() {
        let mut setup = setup(TargetFirmware::CURRENT);
        let data = seal(&mut setup, SealKey::DecryptDeviceUniqueData, &content(0x40));
        store(&setup, &data);
        setup.set_device_id_lot(1);
        assert_eq!(call(&mut setup, DECRYPT, 0, data.len()), 2);
    }

    #[test]
    fn checks_sizes() {
        let setup = setup(TargetFirmware::V4_0_0);
        let monitor = &setup.monitor;
        let is_valid = |mode, size, is_device_unique| {
            let result = monitor.check_device_data_size(mode, size, is_device_unique);
            result.is_ok()
        };
        assert!(!is_valid(Mode::Decrypt, 0x30, true));
        assert!(is_valid(Mode::Decrypt, 0x31, true));
        assert!(!is_valid(Mode::Decrypt, 0x10, false));
        assert!(is_valid(Mode::Decrypt, 0x11, false));
        assert!(is_valid(Mode::Decrypt, 0x240, true));
        assert!(!is_valid(Mode::Decrypt, 0x241, true));
        assert!(!is_valid(Mode::ImportSslKey, 0x12F, true));
        assert!(is_valid(Mode::ImportSslKey, 0x130, true));
        assert!(is_valid(Mode::ImportLotusKey, 0x110, false));
        assert!(!is_valid(Mode::ImportLotusKey, 0x10F, false));
    }

    #[test]
    fn only_the_first_consoles_take_data_without_a_mac() {
        let setup = Setup::new(HardwareType::Iowa, TargetFirmware::V4_0_0);
        let monitor = &setup.monitor;
        let result = monitor.check_device_data_size(Mode::Decrypt, 0x40, false);
        assert_eq!(result, Err(CallError::InvalidArgument));
    }

    #[test]
    fn imports_keys() {
        let mut setup = setup(TargetFirmware::CURRENT);
        let content = content(0x210);
        let data = seal(&mut setup, SealKey::ImportEsDeviceKey, &content);
        store(&setup, &data);
        assert_eq!(call(&mut setup, DECRYPT, 2, data.len()), 0);
        let monitor = &setup.monitor;
        let exponents = &monitor.context.rsa_private_exponents;
        assert_eq!(
            exponents[ImportRsaKey::EsDrmCert as usize],
            content[..0x100]
        );
        // The normal world does not see the key.
        assert_eq!(load(&setup, data.len()), data);

        let slot = ams_exo_se::RsaKeySlot::new(0);
        let monitor = &mut setup.monitor;
        assert!(monitor.load_rsa_key(slot, ImportRsaKey::EsDrmCert));
        assert!(!monitor.load_rsa_key(slot, ImportRsaKey::Ssl));

        for option in [5, 7, 8] {
            assert_eq!(call(&mut setup, DECRYPT, option, data.len()), 2);
        }
    }

    #[test]
    fn legacy_calls_need_exact_sizes() {
        let mut setup = setup(TargetFirmware::V4_1_0);
        const IMPORT_LOTUS_KEY: u64 = 0xC300_100E;
        const IMPORT_ES_DEVICE_KEY: u64 = 0xC300_100C;
        let content = content(0x210);
        let data = seal(&mut setup, SealKey::ImportEsDeviceKey, &content);
        store(&setup, &data);
        assert_eq!(call(&mut setup, IMPORT_ES_DEVICE_KEY, 1, 0x240), 0);
        assert_eq!(call(&mut setup, IMPORT_ES_DEVICE_KEY, 1, 0x230), 2);
        // Without a MAC, the console takes anything.
        assert_eq!(call(&mut setup, IMPORT_ES_DEVICE_KEY, 0, 0x220), 0);
        assert_eq!(call(&mut setup, IMPORT_LOTUS_KEY, 0, 0x110), 0);
        assert_eq!(call(&mut setup, IMPORT_LOTUS_KEY, 0, 0x120), 2);

        let data = seal(&mut setup, SealKey::ImportLotusKey, &content[..0x100]);
        store(&setup, &data);
        assert_eq!(call(&mut setup, IMPORT_LOTUS_KEY, 1, 0x130), 0);
        let exponents = &setup.monitor.context.rsa_private_exponents;
        assert_eq!(exponents[ImportRsaKey::Lotus as usize], content[..0x100]);
    }

    #[test]
    fn changes_the_key_of_data() {
        let mut setup = setup(TargetFirmware::CURRENT);
        let content = content(0x100);
        let data = seal(&mut setup, SealKey::ReencryptDeviceUniqueData, &content);
        store(&setup, &data);
        let addresses = [PAGE + 0x800, PAGE + 0x810, PAGE + 0x820, PAGE + 0x830];
        let size = data.len() as u64;
        let call = |setup: &mut Setup, [old, new, old_source, new_source]: [u64; 4]| {
            let id = 0xC300_D60C;
            let mut arguments = Arguments([id, old, new, 3, PAGE, size, old_source, new_source]);
            assert_eq!(setup.monitor.handle_call(0, &mut arguments), None);
            arguments.0[0]
        };
        let mut wrong = addresses;
        wrong[1] = PAGE + 0xFF1;
        assert_eq!(call(&mut setup, wrong), 2);
        assert_eq!(call(&mut setup, addresses), 0);

        let mut output = load(&setup, data.len());
        let monitor = &mut setup.monitor;
        let device_id_high =
            monitor.open_device_data(SealKey::ImportSslKey, &NEW_KEYS, &mut output, true);
        assert_eq!(device_id_high, Ok(0x57));
        assert_eq!(output[..content.len()], content);
    }
}
