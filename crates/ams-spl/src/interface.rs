// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{
    InBuffer, InNonSecureBuffer, InPointerBuffer, OutBuffer, OutCopyHandle, OutNonSecureBuffer,
    OutPointerBuffer, Result, interface,
};

use crate::{AccessKey, AesKey, BootReasonValue, Cmac, IvCtr, KeySource};

interface! {
    /// `csrng`, which has nothing but random numbers.
    pub trait IRandomInterface(0xBDE3_3ED4) => RandomInterfaceClient {
        [0] fn generate_random_bytes(&self, output: OutBuffer<'_>) -> Result;
    }
}

interface! {
    /// `spl:` before 4.0.0, where it has the commands of all services.
    pub trait IDeprecatedGeneralInterface(0x127D_DBD0) => DeprecatedGeneralInterfaceClient {
        [0] fn get_config(&self, item: u32) -> Result<u64>;
        [1] fn modular_exponentiate(
            &self,
            output: OutPointerBuffer<'_>,
            base: InPointerBuffer<'_>,
            exponent: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
        ) -> Result;
        [2] fn generate_aes_kek(&self, key_source: KeySource, generation: u32, option: u32)
            -> Result<AccessKey>;
        [3] fn load_aes_key(&self, key_slot: i32, access_key: AccessKey, key_source: KeySource)
            -> Result;
        [4] fn generate_aes_key(&self, access_key: AccessKey, key_source: KeySource)
            -> Result<AesKey>;
        [5] fn set_config(&self, item: u32, value: u64) -> Result;
        [7] fn generate_random_bytes(&self, output: OutPointerBuffer<'_>) -> Result;
        [9] fn decrypt_and_store_gc_key(
            &self,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
            option: u32,
        ) -> Result;
        /// Returns the size of the message.
        [10] fn decrypt_gc_message(
            &self,
            output: OutPointerBuffer<'_>,
            base: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
            label_digest: InPointerBuffer<'_>,
        ) -> Result<u32>;
        [11] fn is_development(&self) -> Result<bool>;
        [12] fn generate_specific_aes_key(&self, key_source: KeySource, generation: u32, which: u32)
            -> Result<AesKey>;
        [13] fn decrypt_device_unique_data(
            &self,
            output: OutPointerBuffer<'_>,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
            option: u32,
        ) -> Result;
        [14] fn decrypt_aes_key(&self, key_source: KeySource, generation: u32, option: u32)
            -> Result<AesKey>;
        [15, V1_0_0..=V1_0_0] fn compute_ctr_deprecated(
            &self,
            output: OutBuffer<'_>,
            key_slot: i32,
            input: InBuffer<'_>,
            iv: IvCtr,
        ) -> Result;
        [15, V2_0_0..] fn compute_ctr(
            &self,
            output: OutNonSecureBuffer<'_>,
            key_slot: i32,
            input: InNonSecureBuffer<'_>,
            iv: IvCtr,
        ) -> Result;
        [16] fn compute_cmac(&self, key_slot: i32, input: InPointerBuffer<'_>) -> Result<Cmac>;
        [17] fn load_es_device_key(
            &self,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
            option: u32,
        ) -> Result;
        [18, V1_0_0..=V2_3_0] fn prepare_es_title_key_deprecated(
            &self,
            base: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
            label_digest: InPointerBuffer<'_>,
        ) -> Result<AccessKey>;
        [18, V3_0_0..] fn prepare_es_title_key(
            &self,
            base: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
            label_digest: InPointerBuffer<'_>,
            generation: u32,
        ) -> Result<AccessKey>;
        [19] fn load_prepared_aes_key(&self, key_slot: i32, access_key: AccessKey) -> Result;
        [20, V2_0_0..=V2_3_0] fn prepare_common_es_title_key_deprecated(
            &self,
            key_source: KeySource,
        ) -> Result<AccessKey>;
        [20, V3_0_0..] fn prepare_common_es_title_key(&self, key_source: KeySource, generation: u32)
            -> Result<AccessKey>;
        [21] fn allocate_aes_key_slot(&self) -> Result<i32>;
        [22] fn deallocate_aes_key_slot(&self, key_slot: i32) -> Result;
        [23] fn get_aes_key_slot_available_event(&self) -> Result<OutCopyHandle>;
        [24, V3_0_0..] fn set_boot_reason(&self, boot_reason: BootReasonValue) -> Result;
        [25, V3_0_0..] fn get_boot_reason(&self) -> Result<BootReasonValue>;
    }
}

interface! {
    /// \[4.0.0+\] `spl:`.
    pub trait IGeneralInterface(0x127D_DBD0) => GeneralInterfaceClient {
        [0] fn get_config(&self, item: u32) -> Result<u64>;
        [1] fn modular_exponentiate(
            &self,
            output: OutPointerBuffer<'_>,
            base: InPointerBuffer<'_>,
            exponent: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
        ) -> Result;
        [5] fn set_config(&self, item: u32, value: u64) -> Result;
        [7] fn generate_random_bytes(&self, output: OutPointerBuffer<'_>) -> Result;
        [11] fn is_development(&self) -> Result<bool>;
        [24, V3_0_0..] fn set_boot_reason(&self, boot_reason: BootReasonValue) -> Result;
        [25, V3_0_0..] fn get_boot_reason(&self) -> Result<BootReasonValue>;
    }
}

interface! {
    /// \[4.0.0+\] `spl:mig`, and what the services for keys have in common.
    pub trait ICryptoInterface(0xEF35_98D9): IGeneralInterface => CryptoInterfaceClient {
        [2] fn generate_aes_kek(&self, key_source: KeySource, generation: u32, option: u32)
            -> Result<AccessKey>;
        [3] fn load_aes_key(&self, key_slot: i32, access_key: AccessKey, key_source: KeySource)
            -> Result;
        [4] fn generate_aes_key(&self, access_key: AccessKey, key_source: KeySource)
            -> Result<AesKey>;
        [14] fn decrypt_aes_key(&self, key_source: KeySource, generation: u32, option: u32)
            -> Result<AesKey>;
        [15] fn compute_ctr(
            &self,
            output: OutNonSecureBuffer<'_>,
            key_slot: i32,
            input: InNonSecureBuffer<'_>,
            iv: IvCtr,
        ) -> Result;
        [16] fn compute_cmac(&self, key_slot: i32, input: InPointerBuffer<'_>) -> Result<Cmac>;
        [21] fn allocate_aes_key_slot(&self) -> Result<i32>;
        [22] fn deallocate_aes_key_slot(&self, key_slot: i32) -> Result;
        [23] fn get_aes_key_slot_available_event(&self) -> Result<OutCopyHandle>;
    }
}

interface! {
    /// \[4.0.0+\] What the services for data of one console have in common.
    pub trait IDeviceUniqueDataInterface(0xADAD_1D0A): ICryptoInterface
        => DeviceUniqueDataInterfaceClient
    {
        [13, ..=V4_1_0] fn decrypt_device_unique_data_deprecated(
            &self,
            output: OutPointerBuffer<'_>,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
            option: u32,
        ) -> Result;
        [13, V5_0_0..] fn decrypt_device_unique_data(
            &self,
            output: OutPointerBuffer<'_>,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
        ) -> Result;
    }
}

interface! {
    /// \[4.0.0+\] `spl:ssl`.
    pub trait ISslInterface(0x0E1D_71B7): IDeviceUniqueDataInterface => SslInterfaceClient {
        [26, V5_0_0..] fn decrypt_and_store_ssl_client_cert_key(
            &self,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
        ) -> Result;
        [27, V5_0_0..] fn modular_exponentiate_with_ssl_client_cert_key(
            &self,
            output: OutPointerBuffer<'_>,
            base: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
        ) -> Result;
    }
}

interface! {
    /// \[4.0.0+\] `spl:es`.
    pub trait IEsInterface(0x346D_5001): IDeviceUniqueDataInterface => EsInterfaceClient {
        [17, ..=V4_1_0] fn load_es_device_key_deprecated(
            &self,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
            option: u32,
        ) -> Result;
        [17, V5_0_0..] fn load_es_device_key(
            &self,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
        ) -> Result;
        [18] fn prepare_es_title_key(
            &self,
            base: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
            label_digest: InPointerBuffer<'_>,
            generation: u32,
        ) -> Result<AccessKey>;
        [20, V2_0_0..] fn prepare_common_es_title_key(&self, key_source: KeySource, generation: u32)
            -> Result<AccessKey>;
        [28, V5_0_0..] fn decrypt_and_store_drm_device_cert_key(
            &self,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
        ) -> Result;
        [29, V5_0_0..] fn modular_exponentiate_with_drm_device_cert_key(
            &self,
            output: OutPointerBuffer<'_>,
            base: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
        ) -> Result;
        [31, V6_0_0..] fn prepare_es_archive_key(
            &self,
            base: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
            label_digest: InPointerBuffer<'_>,
            generation: u32,
        ) -> Result<AccessKey>;
        [32, V6_0_0..] fn load_prepared_aes_key(&self, key_slot: i32, access_key: AccessKey)
            -> Result;
        [33, V18_0_0..] fn prepare_es_unknown2_key(
            &self,
            base: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
            label_digest: InPointerBuffer<'_>,
            generation: u32,
        ) -> Result<AccessKey>;
    }
}

interface! {
    /// \[4.0.0+\] `spl:manu`.
    pub trait IManuInterface(0xF564_3734): IDeviceUniqueDataInterface => ManuInterfaceClient {
        [30] fn reencrypt_device_unique_data(
            &self,
            output: OutPointerBuffer<'_>,
            source: InPointerBuffer<'_>,
            access_key_dec: AccessKey,
            source_dec: KeySource,
            access_key_enc: AccessKey,
            source_enc: KeySource,
            option: u32,
        ) -> Result;
    }
}

interface! {
    /// \[4.0.0+\] `spl:fs`.
    pub trait IFsInterface(0x682B_3803): ICryptoInterface => FsInterfaceClient {
        [9, ..=V4_1_0] fn decrypt_and_store_gc_key_deprecated(
            &self,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
            option: u32,
        ) -> Result;
        [9, V5_0_0..] fn decrypt_and_store_gc_key(
            &self,
            source: InPointerBuffer<'_>,
            access_key: AccessKey,
            key_source: KeySource,
        ) -> Result;
        /// Returns the size of the message.
        [10] fn decrypt_gc_message(
            &self,
            output: OutPointerBuffer<'_>,
            base: InPointerBuffer<'_>,
            modulus: InPointerBuffer<'_>,
            label_digest: InPointerBuffer<'_>,
        ) -> Result<u32>;
        [12] fn generate_specific_aes_key(&self, key_source: KeySource, generation: u32, which: u32)
            -> Result<AesKey>;
        [19] fn load_prepared_aes_key(&self, key_slot: i32, access_key: AccessKey) -> Result;
        [31, V5_0_0..] fn get_package2_hash(&self, output: OutPointerBuffer<'_>) -> Result;
    }
}
