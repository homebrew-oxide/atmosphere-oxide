// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

crate::open_enum! {
    /// The number of a function of the secure monitor for user processes.
    ///
    /// Bits 8 to 15 tell which registers have addresses, see [`Self::has_address_in`].
    #[doc(alias = "FunctionId")]
    pub struct Function(u32) {
        SET_CONFIG = 0xC300_0401,
        GET_CONFIG = 0xC300_0002,
        GET_RESULT = 0xC300_0003,
        GET_RESULT_DATA = 0xC300_0404,
        MODULAR_EXPONENTIATE = 0xC300_0E05,
        GENERATE_RANDOM_BYTES = 0xC300_0006,
        GENERATE_AES_KEK = 0xC300_0007,
        LOAD_AES_KEY = 0xC300_0008,
        COMPUTE_AES = 0xC300_0009,
        GENERATE_SPECIFIC_AES_KEY = 0xC300_000A,
        COMPUTE_CMAC = 0xC300_040B,
        /// \[5.0.0+\]
        REENCRYPT_DEVICE_UNIQUE_DATA = 0xC300_D60C,
        DECRYPT_DEVICE_UNIQUE_DATA = 0xC300_100D,
        MODULAR_EXPONENTIATE_WITH_STORAGE_KEY = 0xC300_060F,
        PREPARE_ES_DEVICE_UNIQUE_KEY = 0xC300_0610,
        LOAD_PREPARED_AES_KEY = 0xC300_0011,
        PREPARE_COMMON_ES_TITLE_KEY = 0xC300_0012,

        /// \[1.0.0-4.1.0\]
        LOAD_ES_DEVICE_KEY = 0xC300_100C,
        /// \[1.0.0-4.1.0\]
        DECRYPT_AND_STORE_GC_KEY = 0xC300_100E,

        // Only the secure monitor of Atmosphère has the rest.
        ATMOSPHERE_IRAM_COPY = 0xF000_0201,
        ATMOSPHERE_READ_WRITE_REGISTER = 0xF000_0002,
        ATMOSPHERE_GET_EMUMMC_CONFIG = 0xF000_0404,
    }
}

impl Function {
    /// Returns whether a register has an address of the caller. The kernel replaces it with the
    /// physical one, and the page stays in memory until the call returns.
    pub const fn has_address_in(self, register: usize) -> bool {
        register < crate::REGISTER_COUNT && self.0 >> (8 + register) & 1 != 0
    }
}

/// What the security engine does with a key.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CipherMode {
    CbcEncrypt = 0,
    CbcDecrypt = 1,
    Ctr = 2,
}

/// Returns the mode argument of [`Function::COMPUTE_AES`].
#[doc(alias = "GetComputeAesMode")]
pub const fn aes_mode(mode: CipherMode, key_slot: u32) -> u32 {
    (mode as u32) << 4 | key_slot & 7
}

crate::open_enum! {
    /// \[5.0.0+\] What happens to data that only one console can decrypt.
    pub struct DeviceUniqueDataMode(u32) {
        DECRYPT_DEVICE_UNIQUE_DATA = 0,
        DECRYPT_AND_STORE_GC_KEY = 1,
        DECRYPT_AND_STORE_ES_DEVICE_KEY = 2,
        DECRYPT_AND_STORE_SSL_KEY = 3,
        DECRYPT_AND_STORE_DRM_DEVICE_CERT_KEY = 4,
    }
}

/// A private key in the secure monitor.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "ModularExponentiateWithStorageKeyMode")]
pub enum StorageKeyMode {
    Gc = 0,
    Ssl = 1,
    DrmDeviceCert = 2,
}

/// What a key for `es` is for.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EsDeviceUniqueKeyType {
    TitleKey = 0,
    ArchiveKey = 1,
    /// \[18.0.0+\] The name is not known.
    Unknown2 = 2,
}

/// Returns the last argument of [`Function::PREPARE_ES_DEVICE_UNIQUE_KEY`].
#[doc(alias = "GetPrepareEsDeviceUniqueKeyOption")]
pub const fn es_device_unique_key_option(kind: EsDeviceUniqueKeyType, generation: u32) -> u32 {
    (kind as u32) << 6 | generation & 0x3F
}
