// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Calls to the secure monitor.
//!
//! The monitor accepts most of them only from the last processor core, and only the service `spl`
//! should make those. The calls that Atmosphère adds work on every core.
//!
//! Every buffer has to be within one page of memory, or the call fails with
//! [`SECURE_MONITOR_INVALID_ARGUMENT`](ams_results::spl::SECURE_MONITOR_INVALID_ARGUMENT).

use ams_results::Result;
use ams_smc::{
    ConfigItem, DeviceUniqueDataMode, EsDeviceUniqueKeyType, Function, StorageKeyMode, check,
    es_device_unique_key_option,
};

use crate::{AccessKey, AesKey, Cmac, IvCtr, KeySource};

/// What a call passes to the monitor, and what it gets back.
#[doc(alias = "SecureMonitorArguments")]
pub type Registers = [u64; ams_smc::REGISTER_COUNT];

/// The size of a number for [`SecureMonitor::modular_exponentiate`].
pub const RSA_SIZE: usize = 0x100;

/// An operation of the security engine that still runs, or whose result nobody has fetched yet.
///
/// The engine tells the end with an interrupt. It does only one operation at a time, and calls that
/// need it fail with [`SECURE_MONITOR_BUSY`](ams_results::spl::SECURE_MONITOR_BUSY) until somebody
/// fetches the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "AsyncOperationKey")]
pub struct AsyncOperation(pub u64);

/// Memory for the paths of the redirected eMMC. The monitor needs it to be a page of its own.
#[derive(Clone, Copy, Debug)]
#[repr(C, align(0x1000))]
pub struct EmummcPaths {
    /// The folder with the files of the eMMC.
    pub file_path: [u8; 0x80],
    /// The folder that replaces the one of Nintendo on the SD card.
    pub nintendo_path: [u8; 0x80],
}

impl EmummcPaths {
    pub const EMPTY: Self = Self {
        file_path: [0; 0x80],
        nintendo_path: [0; 0x80],
    };
}

/// Something that answers calls to the secure monitor.
///
/// [`Console`] is the real one. Tests implement [`Self::call`] and get the rest.
pub trait SecureMonitor {
    /// Calls a function with raw registers, and replaces them with the reply.
    ///
    /// # Safety
    ///
    /// The number of the function tells which registers have addresses. The function must be able to
    /// access the memory there without regard for Rust references, for as long as it needs to. What
    /// it does must not break memory safety in other ways, such as through hardware.
    unsafe fn call(&self, registers: &mut Registers);

    /// Sets up to four values, or gives the monitor the address of memory that it keeps.
    ///
    /// On 1.0.0 the memory has a signature. For [`ConfigItem::EXOSPHERE_PAYLOAD_ADDRESS`] it is the
    /// program to start with the next reboot.
    #[doc(alias = "SetConfig")]
    fn set_config_with_memory(
        &self,
        item: ConfigItem,
        values: &[u64],
        memory: Option<&'static [u8]>,
    ) -> Result<AsyncOperation> {
        let mut arguments = [0; 6];
        arguments[0] = item.0.into();
        arguments[1] = memory.map_or(0, address);
        for (argument, value) in arguments[2..].iter_mut().zip(values) {
            *argument = *value;
        }
        // SAFETY: The monitor only reads the memory, which never changes.
        let [_, operation, ..] = unsafe { call(self, Function::SET_CONFIG, &arguments) }?;
        Ok(AsyncOperation(operation))
    }

    fn set_config(&self, item: ConfigItem, value: u64) -> Result {
        self.set_config_with_memory(item, &[value], None).map(drop)
    }

    /// Returns all four values of an item.
    fn config_values(&self, item: ConfigItem) -> Result<[u64; 4]> {
        let [_, a, b, c, d, ..] = call_with_values(self, Function::GET_CONFIG, &[item.0.into()])?;
        Ok([a, b, c, d])
    }

    #[doc(alias = "GetConfig")]
    fn config(&self, item: ConfigItem) -> Result<u64> {
        self.config_values(item).map(|[value, ..]| value)
    }

    /// Fetches the result of an operation without output.
    ///
    /// The outer result is the one of this call. If it is an error, the operation still runs.
    #[doc(alias = "GetResult")]
    fn operation_result(&self, operation: AsyncOperation) -> Result<Result> {
        let [_, result, ..] = call_with_values(self, Function::GET_RESULT, &[operation.0])?;
        Ok(check(result))
    }

    /// Fetches the result of an operation and its output.
    #[doc(alias = "GetResultData")]
    fn operation_output(&self, operation: AsyncOperation, output: &mut [u8]) -> Result<Result> {
        let arguments = [operation.0, address_mut(output), output.len() as u64];
        // SAFETY: The monitor writes only to the borrowed memory, and only until it returns.
        let [_, result, ..] = unsafe { call(self, Function::GET_RESULT_DATA, &arguments) }?;
        Ok(check(result))
    }

    /// Computes `base` to the power of `exponent`. All numbers are big endian.
    #[doc(alias = "ModularExponentiate")]
    fn modular_exponentiate(
        &self,
        base: &[u8; RSA_SIZE],
        exponent: &[u8],
        modulus: &[u8; RSA_SIZE],
    ) -> Result<AsyncOperation> {
        let arguments = [
            address(base),
            address(exponent),
            address(modulus),
            exponent.len() as u64,
        ];
        // SAFETY: The monitor copies the numbers before it returns.
        let [_, operation, ..] = unsafe { call(self, Function::MODULAR_EXPONENTIATE, &arguments) }?;
        Ok(AsyncOperation(operation))
    }

    /// Returns up to 0x38 random bytes.
    #[doc(alias = "GenerateRandomBytes")]
    fn generate_random_bytes(&self, output: &mut [u8]) -> Result {
        let size = output.len() as u64;
        let registers = call_with_values(self, Function::GENERATE_RANDOM_BYTES, &[size])?;
        if let Some(bytes) = bytemuck::bytes_of(&registers)[8..].get(..output.len()) {
            output.copy_from_slice(bytes);
        }
        Ok(())
    }

    #[doc(alias = "GenerateAesKek")]
    fn generate_aes_kek(
        &self,
        source: &KeySource,
        generation: u32,
        option: u32,
    ) -> Result<AccessKey> {
        let [a, b] = bytemuck::cast(source.0);
        let arguments = [a, b, generation.into(), option.into()];
        let [_, a, b, ..] = call_with_values(self, Function::GENERATE_AES_KEK, &arguments)?;
        Ok(AccessKey(bytemuck::cast([a, b])))
    }

    #[doc(alias = "LoadAesKey")]
    fn load_aes_key(&self, key_slot: u32, access_key: &AccessKey, source: &KeySource) -> Result {
        let [a, b] = bytemuck::cast(access_key.0);
        let [c, d] = bytemuck::cast(source.0);
        let arguments = [key_slot.into(), a, b, c, d];
        call_with_values(self, Function::LOAD_AES_KEY, &arguments).map(drop)
    }

    /// Starts to encrypt or decrypt data. `mode` comes from [`ams_smc::aes_mode`].
    ///
    /// # Safety
    ///
    /// Both addresses must be those of lists in the address space of the security engine, and it must
    /// be able to access the memory in the lists until [`Self::operation_result`] has a result.
    #[doc(alias = "ComputeAes")]
    unsafe fn compute_aes(
        &self,
        output_list: u32,
        mode: u32,
        iv: &IvCtr,
        input_list: u32,
        size: usize,
    ) -> Result<AsyncOperation> {
        let [a, b] = bytemuck::cast(iv.0);
        let arguments = [
            mode.into(),
            a,
            b,
            input_list.into(),
            output_list.into(),
            size as u64,
        ];
        // SAFETY: The caller vouches for the memory.
        let [_, operation, ..] = unsafe { call(self, Function::COMPUTE_AES, &arguments) }?;
        Ok(AsyncOperation(operation))
    }

    #[doc(alias = "GenerateSpecificAesKey")]
    fn generate_specific_aes_key(
        &self,
        source: &KeySource,
        generation: u32,
        which: u32,
    ) -> Result<AesKey> {
        let [a, b] = bytemuck::cast(source.0);
        let arguments = [a, b, generation.into(), which.into()];
        let [_, a, b, ..] =
            call_with_values(self, Function::GENERATE_SPECIFIC_AES_KEY, &arguments)?;
        Ok(AesKey(bytemuck::cast([a, b])))
    }

    #[doc(alias = "ComputeCmac")]
    fn compute_cmac(&self, key_slot: u32, data: &[u8]) -> Result<Cmac> {
        let arguments = [key_slot.into(), address(data), data.len() as u64];
        // SAFETY: The monitor only reads the data, and only until it returns.
        let [_, a, b, ..] = unsafe { call(self, Function::COMPUTE_CMAC, &arguments) }?;
        Ok(Cmac(bytemuck::cast([a, b])))
    }

    /// \[5.0.0+\] Decrypts data and encrypts it with another key, in place.
    #[doc(alias = "ReencryptDeviceUniqueData")]
    fn reencrypt_device_unique_data(
        &self,
        data: &mut [u8],
        access_key_dec: &AccessKey,
        source_dec: &KeySource,
        access_key_enc: &AccessKey,
        source_enc: &KeySource,
        option: u32,
    ) -> Result {
        let arguments = [
            address(&access_key_dec.0),
            address(&access_key_enc.0),
            option.into(),
            address_mut(data),
            data.len() as u64,
            address(&source_dec.0),
            address(&source_enc.0),
        ];
        // SAFETY: The monitor writes only to the data, and uses the memory only until it returns.
        unsafe { call(self, Function::REENCRYPT_DEVICE_UNIQUE_DATA, &arguments) }.map(drop)
    }

    /// \[5.0.0+\] Decrypts data in place, or keeps the key in it.
    #[doc(alias = "DecryptDeviceUniqueData")]
    fn decrypt_device_unique_data(
        &self,
        data: &mut [u8],
        access_key: &AccessKey,
        source: &KeySource,
        mode: DeviceUniqueDataMode,
    ) -> Result {
        let function = Function::DECRYPT_DEVICE_UNIQUE_DATA;
        with_data(self, function, data, access_key, source, mode.0).map(drop)
    }

    #[doc(alias = "ModularExponentiateWithStorageKey")]
    fn modular_exponentiate_with_storage_key(
        &self,
        base: &[u8; RSA_SIZE],
        modulus: &[u8; RSA_SIZE],
        mode: StorageKeyMode,
    ) -> Result<AsyncOperation> {
        let arguments = [address(base), address(modulus), (mode as u32).into()];
        let function = Function::MODULAR_EXPONENTIATE_WITH_STORAGE_KEY;
        // SAFETY: The monitor copies the numbers before it returns.
        let [_, operation, ..] = unsafe { call(self, function, &arguments) }?;
        Ok(AsyncOperation(operation))
    }

    /// Decrypts a key for `es`. The output of the operation is an [`AccessKey`].
    ///
    /// Only the first 0x20 bytes of `label_digest` count.
    #[doc(alias = "PrepareEsDeviceUniqueKey")]
    fn prepare_es_device_unique_key(
        &self,
        base: &[u8; RSA_SIZE],
        modulus: &[u8; RSA_SIZE],
        label_digest: &[u8],
        kind: EsDeviceUniqueKeyType,
        generation: u32,
    ) -> Result<AsyncOperation> {
        let mut label = [0u64; 4];
        let label_bytes = bytemuck::bytes_of_mut(&mut label);
        for (byte, source) in label_bytes.iter_mut().zip(label_digest) {
            *byte = *source;
        }
        let [a, b, c, d] = label;
        let option = es_device_unique_key_option(kind, generation);
        let arguments = [address(base), address(modulus), a, b, c, d, option.into()];
        // SAFETY: The monitor copies the numbers before it returns.
        let [_, operation, ..] =
            unsafe { call(self, Function::PREPARE_ES_DEVICE_UNIQUE_KEY, &arguments) }?;
        Ok(AsyncOperation(operation))
    }

    #[doc(alias = "LoadPreparedAesKey")]
    fn load_prepared_aes_key(&self, key_slot: u32, access_key: &AccessKey) -> Result {
        let [a, b] = bytemuck::cast(access_key.0);
        let arguments = [key_slot.into(), a, b];
        call_with_values(self, Function::LOAD_PREPARED_AES_KEY, &arguments).map(drop)
    }

    #[doc(alias = "PrepareCommonEsTitleKey")]
    fn prepare_common_es_title_key(
        &self,
        source: &KeySource,
        generation: u32,
    ) -> Result<AccessKey> {
        let [a, b] = bytemuck::cast(source.0);
        let arguments = [a, b, generation.into()];
        let [_, a, b, ..] =
            call_with_values(self, Function::PREPARE_COMMON_ES_TITLE_KEY, &arguments)?;
        Ok(AccessKey(bytemuck::cast([a, b])))
    }

    /// \[1.0.0-4.1.0\]
    #[doc(alias = "LoadEsDeviceKey")]
    fn load_es_device_key(
        &self,
        data: &mut [u8],
        access_key: &AccessKey,
        source: &KeySource,
        option: u32,
    ) -> Result {
        let function = Function::LOAD_ES_DEVICE_KEY;
        with_data(self, function, data, access_key, source, option).map(drop)
    }

    /// \[1.0.0-4.1.0\] Decrypts data in place and returns its size.
    #[doc(alias = "DecryptDeviceUniqueData")]
    fn decrypt_device_unique_data_deprecated(
        &self,
        data: &mut [u8],
        access_key: &AccessKey,
        source: &KeySource,
        option: u32,
    ) -> Result<usize> {
        let function = Function::DECRYPT_DEVICE_UNIQUE_DATA;
        let [_, size, ..] = with_data(self, function, data, access_key, source, option)?;
        Ok(size as usize)
    }

    /// \[1.0.0-4.1.0\]
    #[doc(alias = "DecryptAndStoreGcKey")]
    fn decrypt_and_store_gc_key(
        &self,
        data: &mut [u8],
        access_key: &AccessKey,
        source: &KeySource,
        option: u32,
    ) -> Result {
        let function = Function::DECRYPT_AND_STORE_GC_KEY;
        with_data(self, function, data, access_key, source, option).map(drop)
    }

    /// Copies data to the internal memory of the processor. The monitor checks the range there.
    #[doc(alias = "AtmosphereCopyToIram")]
    fn copy_to_iram(&self, iram_address: u64, data: &[u8]) -> Result {
        let arguments = [address(data), iram_address, data.len() as u64, 1];
        // SAFETY: The monitor only reads the data. No Rust memory is in the other place.
        unsafe { call(self, Function::ATMOSPHERE_IRAM_COPY, &arguments) }.map(drop)
    }

    /// Copies data from the internal memory of the processor. The monitor checks the range there.
    #[doc(alias = "AtmosphereCopyFromIram")]
    fn copy_from_iram(&self, data: &mut [u8], iram_address: u64) -> Result {
        let arguments = [address_mut(data), iram_address, data.len() as u64, 0];
        // SAFETY: The monitor writes only to the borrowed memory, and only until it returns.
        unsafe { call(self, Function::ATMOSPHERE_IRAM_COPY, &arguments) }.map(drop)
    }

    /// Replaces the bits in `mask` of a hardware register and returns the old value. The monitor has
    /// a list of the registers for which this works.
    ///
    /// # Safety
    ///
    /// The effects of the access must not break memory safety.
    #[doc(alias = "AtmosphereReadWriteRegister")]
    unsafe fn read_write_register(&self, address: u64, mask: u32, value: u32) -> Result<u32> {
        let arguments = [address, mask.into(), value.into()];
        // SAFETY: The caller vouches for the effects.
        let [_, value, ..] =
            unsafe { call(self, Function::ATMOSPHERE_READ_WRITE_REGISTER, &arguments) }?;
        Ok(value as u32)
    }

    /// Returns how the eMMC is redirected, in the layout of the monitor. Only storage 0 has this.
    #[doc(alias = "AtmosphereGetEmummcConfig")]
    fn emummc_config(&self, paths: &mut EmummcPaths, storage: u32) -> Result<[u64; 7]> {
        let paths = core::ptr::from_mut(paths).expose_provenance() as u64;
        let arguments = [storage.into(), paths];
        // SAFETY: The monitor writes only to the page of the paths, and only until it returns.
        let [_, config @ ..] =
            unsafe { call(self, Function::ATMOSPHERE_GET_EMUMMC_CONFIG, &arguments) }?;
        Ok(config)
    }
}

impl<M: SecureMonitor + ?Sized> SecureMonitor for &M {
    unsafe fn call(&self, registers: &mut Registers) {
        // SAFETY: The caller upholds the same contract.
        unsafe { (**self).call(registers) }
    }
}

/// The secure monitor of the console.
#[cfg(target_os = "horizon")]
#[derive(Clone, Copy, Debug)]
pub struct Console;

#[cfg(target_os = "horizon")]
impl SecureMonitor for Console {
    unsafe fn call(&self, registers: &mut Registers) {
        let mut arguments = ams_svc::lp64::SecureMonitorArguments { r: *registers };
        // SAFETY: The caller upholds the contract.
        unsafe { ams_svc_user::call_secure_monitor(&mut arguments) };
        *registers = arguments.r;
    }
}

fn address(memory: &[u8]) -> u64 {
    memory.as_ptr().expose_provenance() as u64
}

fn address_mut(memory: &mut [u8]) -> u64 {
    memory.as_mut_ptr().expose_provenance() as u64
}

/// # Safety
///
/// See [`SecureMonitor::call`].
unsafe fn call<M: SecureMonitor + ?Sized>(
    monitor: &M,
    function: Function,
    arguments: &[u64],
) -> Result<Registers> {
    let mut registers = [0; ams_smc::REGISTER_COUNT];
    registers[0] = function.0.into();
    registers[1..=arguments.len()].copy_from_slice(arguments);
    // SAFETY: The caller upholds the contract.
    unsafe { monitor.call(&mut registers) };
    check(registers[0])?;
    Ok(registers)
}

/// Calls a function that only computes something from the values in the registers.
fn call_with_values<M: SecureMonitor + ?Sized>(
    monitor: &M,
    function: Function,
    arguments: &[u64],
) -> Result<Registers> {
    // SAFETY: The functions that come here have no addresses and change no memory of the program.
    unsafe { call(monitor, function, arguments) }
}

/// Calls one of the functions that decrypt data for one console.
fn with_data<M: SecureMonitor + ?Sized>(
    monitor: &M,
    function: Function,
    data: &mut [u8],
    access_key: &AccessKey,
    source: &KeySource,
    option: u32,
) -> Result<Registers> {
    let [a, b] = bytemuck::cast(access_key.0);
    let [c, d] = bytemuck::cast(source.0);
    let arguments = [
        a,
        b,
        option.into(),
        address_mut(data),
        data.len() as u64,
        c,
        d,
    ];
    // SAFETY: The monitor writes only to the data, and only until it returns.
    unsafe { call(monitor, function, &arguments) }
}
