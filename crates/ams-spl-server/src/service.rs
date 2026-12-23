// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_sf::{
    InBuffer, InNonSecureBuffer, InPointerBuffer, OutBuffer, OutCopyHandle, OutNonSecureBuffer,
    OutPointerBuffer, Result,
};
use ams_smc::{ConfigItem, DeviceUniqueDataMode, EsDeviceUniqueKeyType, StorageKeyMode};
use ams_spl::{
    AccessKey, AesKey, BootReasonValue, Cmac, ICryptoInterface, IDeprecatedGeneralInterface,
    IDeviceUniqueDataInterface, IEsInterface, IFsInterface, IGeneralInterface, IManuInterface,
    IRandomInterface, ISslInterface, IvCtr, KeySource,
};

use crate::key_slots::{Contents, Owner};
use crate::manager::SecureMonitorManager;
use crate::platform::Platform;

/// The object behind a session of any of the services.
///
/// The interface in [`Object`](ams_sf::Object) decides which commands a client can use. Each client
/// needs an object of its own from an [`ObjectPool`](ams_sf::ObjectPool), because the key slots
/// belong to it and become free with it. Only the interfaces without key slots, those of `spl:`
/// since 4.0.0 and `csrng`, can share a `static` one.
#[doc(alias = "GeneralService")]
#[doc(alias = "DeprecatedService")]
#[doc(alias = "CryptoService")]
#[doc(alias = "DeviceUniqueDataService")]
#[doc(alias = "SslService")]
#[doc(alias = "EsService")]
#[doc(alias = "FsService")]
#[doc(alias = "ManuService")]
#[doc(alias = "RandomService")]
pub struct Service<P: Platform>(&'static SecureMonitorManager<P>);

impl<P: Platform> fmt::Debug for Service<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Service").finish_non_exhaustive()
    }
}

impl<P: Platform> Service<P> {
    pub const fn new(manager: &'static SecureMonitorManager<P>) -> Self {
        Self(manager)
    }

    /// Returns the owner of the key slots. An object with slots serves a session, so it does not
    /// move.
    fn owner(&self) -> Owner {
        core::ptr::from_ref(self).addr()
    }
}

impl<P: Platform> Drop for Service<P> {
    fn drop(&mut self) {
        self.0.deallocate_aes_key_slots(self.owner());
    }
}

impl<P: Platform> IRandomInterface for Service<P> {
    fn generate_random_bytes(&self, output: OutBuffer<'_>) -> Result {
        self.0.generate_random_bytes_into(output)
    }
}

impl<P: Platform> IGeneralInterface for Service<P> {
    fn get_config(&self, item: u32) -> Result<u64> {
        self.0.config(ConfigItem(item))
    }

    fn modular_exponentiate(
        &self,
        mut output: OutPointerBuffer<'_>,
        base: InPointerBuffer<'_>,
        exponent: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
    ) -> Result {
        self.0.modular_exponentiate(
            output.as_mut_slice(),
            base.as_slice(),
            exponent.as_slice(),
            modulus.as_slice(),
        )
    }

    fn set_config(&self, item: u32, value: u64) -> Result {
        self.0.set_config(ConfigItem(item), value)
    }

    fn generate_random_bytes(&self, mut output: OutPointerBuffer<'_>) -> Result {
        self.0.generate_random_bytes(output.as_mut_slice())
    }

    fn is_development(&self) -> Result<bool> {
        self.0.is_development()
    }

    fn set_boot_reason(&self, boot_reason: BootReasonValue) -> Result {
        self.0.set_boot_reason(boot_reason)
    }

    fn get_boot_reason(&self) -> Result<BootReasonValue> {
        self.0.boot_reason()
    }
}

impl<P: Platform> ICryptoInterface for Service<P> {
    fn generate_aes_kek(
        &self,
        key_source: KeySource,
        generation: u32,
        option: u32,
    ) -> Result<AccessKey> {
        self.0.generate_aes_kek(&key_source, generation, option)
    }

    fn load_aes_key(&self, key_slot: i32, access_key: AccessKey, key_source: KeySource) -> Result {
        let contents = Contents::Key(access_key, key_source);
        self.0.load_aes_key(key_slot, self.owner(), contents)
    }

    fn generate_aes_key(&self, access_key: AccessKey, key_source: KeySource) -> Result<AesKey> {
        self.0.generate_aes_key(&access_key, &key_source)
    }

    fn decrypt_aes_key(
        &self,
        key_source: KeySource,
        generation: u32,
        option: u32,
    ) -> Result<AesKey> {
        self.0.decrypt_aes_key(&key_source, generation, option)
    }

    fn compute_ctr(
        &self,
        output: OutNonSecureBuffer<'_>,
        key_slot: i32,
        input: InNonSecureBuffer<'_>,
        iv: IvCtr,
    ) -> Result {
        self.0
            .compute_ctr(output, key_slot, self.owner(), input, &iv)
    }

    fn compute_cmac(&self, key_slot: i32, input: InPointerBuffer<'_>) -> Result<Cmac> {
        self.0
            .compute_cmac(key_slot, self.owner(), input.as_slice())
    }

    fn allocate_aes_key_slot(&self) -> Result<i32> {
        self.0.allocate_aes_key_slot(self.owner())
    }

    fn deallocate_aes_key_slot(&self, key_slot: i32) -> Result {
        self.0.deallocate_aes_key_slot(key_slot, self.owner())
    }

    fn get_aes_key_slot_available_event(&self) -> Result<OutCopyHandle> {
        Ok(self.0.aes_key_slot_available_event())
    }
}

impl<P: Platform> IDeviceUniqueDataInterface for Service<P> {
    fn decrypt_device_unique_data_deprecated(
        &self,
        mut output: OutPointerBuffer<'_>,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
        option: u32,
    ) -> Result {
        let (output, source) = (output.as_mut_slice(), source.as_slice());
        self.0
            .decrypt_device_unique_data(output, source, &access_key, &key_source, option)
    }

    fn decrypt_device_unique_data(
        &self,
        output: OutPointerBuffer<'_>,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
    ) -> Result {
        let option = DeviceUniqueDataMode::DECRYPT_DEVICE_UNIQUE_DATA.0;
        self.decrypt_device_unique_data_deprecated(output, source, access_key, key_source, option)
    }
}

impl<P: Platform> ISslInterface for Service<P> {
    fn decrypt_and_store_ssl_client_cert_key(
        &self,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
    ) -> Result {
        let option = DeviceUniqueDataMode::DECRYPT_AND_STORE_SSL_KEY.0;
        self.0
            .decrypt_and_store_key(source.as_slice(), &access_key, &key_source, option)
    }

    fn modular_exponentiate_with_ssl_client_cert_key(
        &self,
        mut output: OutPointerBuffer<'_>,
        base: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
    ) -> Result {
        self.0.modular_exponentiate_with_storage_key(
            output.as_mut_slice(),
            base.as_slice(),
            modulus.as_slice(),
            StorageKeyMode::Ssl,
        )
    }
}

impl<P: Platform> Service<P> {
    fn prepare_key(
        &self,
        base: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
        label_digest: InPointerBuffer<'_>,
        kind: EsDeviceUniqueKeyType,
        generation: u32,
    ) -> Result<AccessKey> {
        self.0.prepare_es_device_unique_key(
            base.as_slice(),
            modulus.as_slice(),
            label_digest.as_slice(),
            kind,
            generation,
        )
    }
}

impl<P: Platform> IEsInterface for Service<P> {
    fn load_es_device_key_deprecated(
        &self,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
        option: u32,
    ) -> Result {
        self.0
            .load_es_device_key(source.as_slice(), &access_key, &key_source, option)
    }

    fn load_es_device_key(
        &self,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
    ) -> Result {
        let option = DeviceUniqueDataMode::DECRYPT_AND_STORE_ES_DEVICE_KEY.0;
        self.load_es_device_key_deprecated(source, access_key, key_source, option)
    }

    fn prepare_es_title_key(
        &self,
        base: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
        label_digest: InPointerBuffer<'_>,
        generation: u32,
    ) -> Result<AccessKey> {
        let kind = EsDeviceUniqueKeyType::TitleKey;
        self.prepare_key(base, modulus, label_digest, kind, generation)
    }

    fn prepare_common_es_title_key(
        &self,
        key_source: KeySource,
        generation: u32,
    ) -> Result<AccessKey> {
        self.0.prepare_common_es_title_key(&key_source, generation)
    }

    fn decrypt_and_store_drm_device_cert_key(
        &self,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
    ) -> Result {
        let option = DeviceUniqueDataMode::DECRYPT_AND_STORE_DRM_DEVICE_CERT_KEY.0;
        self.0
            .decrypt_and_store_key(source.as_slice(), &access_key, &key_source, option)
    }

    fn modular_exponentiate_with_drm_device_cert_key(
        &self,
        mut output: OutPointerBuffer<'_>,
        base: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
    ) -> Result {
        self.0.modular_exponentiate_with_storage_key(
            output.as_mut_slice(),
            base.as_slice(),
            modulus.as_slice(),
            StorageKeyMode::DrmDeviceCert,
        )
    }

    fn prepare_es_archive_key(
        &self,
        base: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
        label_digest: InPointerBuffer<'_>,
        generation: u32,
    ) -> Result<AccessKey> {
        let kind = EsDeviceUniqueKeyType::ArchiveKey;
        self.prepare_key(base, modulus, label_digest, kind, generation)
    }

    fn load_prepared_aes_key(&self, key_slot: i32, access_key: AccessKey) -> Result {
        let contents = Contents::Prepared(access_key);
        self.0.load_aes_key(key_slot, self.owner(), contents)
    }

    fn prepare_es_unknown2_key(
        &self,
        base: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
        label_digest: InPointerBuffer<'_>,
        generation: u32,
    ) -> Result<AccessKey> {
        let kind = EsDeviceUniqueKeyType::Unknown2;
        self.prepare_key(base, modulus, label_digest, kind, generation)
    }
}

impl<P: Platform> IManuInterface for Service<P> {
    fn reencrypt_device_unique_data(
        &self,
        mut output: OutPointerBuffer<'_>,
        source: InPointerBuffer<'_>,
        access_key_dec: AccessKey,
        source_dec: KeySource,
        access_key_enc: AccessKey,
        source_enc: KeySource,
        option: u32,
    ) -> Result {
        self.0.reencrypt_device_unique_data(
            output.as_mut_slice(),
            source.as_slice(),
            &access_key_dec,
            &source_dec,
            &access_key_enc,
            &source_enc,
            option,
        )
    }
}

impl<P: Platform> IFsInterface for Service<P> {
    fn decrypt_and_store_gc_key_deprecated(
        &self,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
        option: u32,
    ) -> Result {
        self.0
            .decrypt_and_store_key(source.as_slice(), &access_key, &key_source, option)
    }

    fn decrypt_and_store_gc_key(
        &self,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
    ) -> Result {
        let option = DeviceUniqueDataMode::DECRYPT_AND_STORE_GC_KEY.0;
        self.decrypt_and_store_gc_key_deprecated(source, access_key, key_source, option)
    }

    fn decrypt_gc_message(
        &self,
        mut output: OutPointerBuffer<'_>,
        base: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
        label_digest: InPointerBuffer<'_>,
    ) -> Result<u32> {
        self.0.decrypt_gc_message(
            output.as_mut_slice(),
            base.as_slice(),
            modulus.as_slice(),
            label_digest.as_slice(),
        )
    }

    fn generate_specific_aes_key(
        &self,
        key_source: KeySource,
        generation: u32,
        which: u32,
    ) -> Result<AesKey> {
        self.0
            .generate_specific_aes_key(&key_source, generation, which)
    }

    fn load_prepared_aes_key(&self, key_slot: i32, access_key: AccessKey) -> Result {
        IEsInterface::load_prepared_aes_key(self, key_slot, access_key)
    }

    fn get_package2_hash(&self, mut output: OutPointerBuffer<'_>) -> Result {
        self.0.package2_hash(output.as_mut_slice())
    }
}

/// Has the same commands as the other interfaces together.
impl<P: Platform> IDeprecatedGeneralInterface for Service<P> {
    fn get_config(&self, item: u32) -> Result<u64> {
        IGeneralInterface::get_config(self, item)
    }

    fn modular_exponentiate(
        &self,
        output: OutPointerBuffer<'_>,
        base: InPointerBuffer<'_>,
        exponent: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
    ) -> Result {
        IGeneralInterface::modular_exponentiate(self, output, base, exponent, modulus)
    }

    fn generate_aes_kek(
        &self,
        key_source: KeySource,
        generation: u32,
        option: u32,
    ) -> Result<AccessKey> {
        ICryptoInterface::generate_aes_kek(self, key_source, generation, option)
    }

    fn load_aes_key(&self, key_slot: i32, access_key: AccessKey, key_source: KeySource) -> Result {
        ICryptoInterface::load_aes_key(self, key_slot, access_key, key_source)
    }

    fn generate_aes_key(&self, access_key: AccessKey, key_source: KeySource) -> Result<AesKey> {
        ICryptoInterface::generate_aes_key(self, access_key, key_source)
    }

    fn set_config(&self, item: u32, value: u64) -> Result {
        IGeneralInterface::set_config(self, item, value)
    }

    fn generate_random_bytes(&self, output: OutPointerBuffer<'_>) -> Result {
        IGeneralInterface::generate_random_bytes(self, output)
    }

    fn decrypt_and_store_gc_key(
        &self,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
        option: u32,
    ) -> Result {
        self.decrypt_and_store_gc_key_deprecated(source, access_key, key_source, option)
    }

    fn decrypt_gc_message(
        &self,
        output: OutPointerBuffer<'_>,
        base: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
        label_digest: InPointerBuffer<'_>,
    ) -> Result<u32> {
        IFsInterface::decrypt_gc_message(self, output, base, modulus, label_digest)
    }

    fn is_development(&self) -> Result<bool> {
        IGeneralInterface::is_development(self)
    }

    fn generate_specific_aes_key(
        &self,
        key_source: KeySource,
        generation: u32,
        which: u32,
    ) -> Result<AesKey> {
        IFsInterface::generate_specific_aes_key(self, key_source, generation, which)
    }

    fn decrypt_device_unique_data(
        &self,
        output: OutPointerBuffer<'_>,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
        option: u32,
    ) -> Result {
        self.decrypt_device_unique_data_deprecated(output, source, access_key, key_source, option)
    }

    fn decrypt_aes_key(
        &self,
        key_source: KeySource,
        generation: u32,
        option: u32,
    ) -> Result<AesKey> {
        ICryptoInterface::decrypt_aes_key(self, key_source, generation, option)
    }

    fn compute_ctr_deprecated(
        &self,
        output: OutBuffer<'_>,
        key_slot: i32,
        input: InBuffer<'_>,
        iv: IvCtr,
    ) -> Result {
        self.0
            .compute_ctr(output, key_slot, self.owner(), input, &iv)
    }

    fn compute_ctr(
        &self,
        output: OutNonSecureBuffer<'_>,
        key_slot: i32,
        input: InNonSecureBuffer<'_>,
        iv: IvCtr,
    ) -> Result {
        ICryptoInterface::compute_ctr(self, output, key_slot, input, iv)
    }

    fn compute_cmac(&self, key_slot: i32, input: InPointerBuffer<'_>) -> Result<Cmac> {
        ICryptoInterface::compute_cmac(self, key_slot, input)
    }

    fn load_es_device_key(
        &self,
        source: InPointerBuffer<'_>,
        access_key: AccessKey,
        key_source: KeySource,
        option: u32,
    ) -> Result {
        self.load_es_device_key_deprecated(source, access_key, key_source, option)
    }

    fn prepare_es_title_key_deprecated(
        &self,
        base: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
        label_digest: InPointerBuffer<'_>,
    ) -> Result<AccessKey> {
        IEsInterface::prepare_es_title_key(self, base, modulus, label_digest, 0)
    }

    fn prepare_es_title_key(
        &self,
        base: InPointerBuffer<'_>,
        modulus: InPointerBuffer<'_>,
        label_digest: InPointerBuffer<'_>,
        generation: u32,
    ) -> Result<AccessKey> {
        IEsInterface::prepare_es_title_key(self, base, modulus, label_digest, generation)
    }

    fn load_prepared_aes_key(&self, key_slot: i32, access_key: AccessKey) -> Result {
        IEsInterface::load_prepared_aes_key(self, key_slot, access_key)
    }

    fn prepare_common_es_title_key_deprecated(&self, key_source: KeySource) -> Result<AccessKey> {
        IEsInterface::prepare_common_es_title_key(self, key_source, 0)
    }

    fn prepare_common_es_title_key(
        &self,
        key_source: KeySource,
        generation: u32,
    ) -> Result<AccessKey> {
        IEsInterface::prepare_common_es_title_key(self, key_source, generation)
    }

    fn allocate_aes_key_slot(&self) -> Result<i32> {
        ICryptoInterface::allocate_aes_key_slot(self)
    }

    fn deallocate_aes_key_slot(&self, key_slot: i32) -> Result {
        ICryptoInterface::deallocate_aes_key_slot(self, key_slot)
    }

    fn get_aes_key_slot_available_event(&self) -> Result<OutCopyHandle> {
        ICryptoInterface::get_aes_key_slot_available_event(self)
    }

    fn set_boot_reason(&self, boot_reason: BootReasonValue) -> Result {
        IGeneralInterface::set_boot_reason(self, boot_reason)
    }

    fn get_boot_reason(&self) -> Result<BootReasonValue> {
        IGeneralInterface::get_boot_reason(self)
    }
}
