// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_crypto::{Aes128, CtrDrbg, DrbgError, Sha256, oaep};
use ams_os::{ClearMode, KernelEvent, Mutex, expect_success, target_firmware};
use ams_results::{Result, spl};
use ams_sf::{InBuffer, OutBuffer, OutCopyHandle, TargetFirmware, Transfer};
use ams_smc::{CipherMode, DeviceUniqueDataMode, EsDeviceUniqueKeyType, StorageKeyMode, aes_mode};
use ams_spl::smc::{AsyncOperation, RSA_SIZE};
use ams_spl::{
    AES_BLOCK_SIZE, AccessKey, AesKey, BootReasonValue, Cmac, ConfigItem, HardwareState,
    HardwareType, IvCtr, KeySource,
};

use crate::engine::{ClientMemory, Engine, WorkBuffer};
use crate::key_slots::{Contents, KeySlots, Owner, Slot};
use crate::platform::Platform;

type Random = CtrDrbg<Aes128>;

/// The initial vector, the authentication code, padding and the ID of the console.
#[doc(alias = "DeviceUniqueDataMetaDataSize")]
const DEVICE_UNIQUE_DATA_OVERHEAD: usize = 0x30;
const MAX_DEVICE_UNIQUE_DATA_SIZE: usize = DEVICE_UNIQUE_DATA_OVERHEAD + 2 * RSA_SIZE + 0x10;
#[doc(alias = "LabelDigestSizeMax")]
const LABEL_DIGEST_SIZE: usize = 0x20;

/// The owner of the slots that the server uses itself.
const SERVER: Owner = 0;

/// The key sources that the server needs itself.
///
/// They are part of the system of the console, so whoever builds the program has to provide them.
#[derive(Clone, Copy, Debug)]
pub struct KeySources {
    /// Decrypts keys for [`Spl::generate_aes_key`](ams_spl::Spl::generate_aes_key).
    #[doc(alias = "KeyGenerationSource")]
    pub key_generation: KeySource,
    /// Decrypts keys for [`Spl::decrypt_aes_key`](ams_spl::Spl::decrypt_aes_key).
    #[doc(alias = "AesKeyDecryptionSource")]
    pub aes_key_decryption: KeySource,
}

/// What the server has after [`SecureMonitorManager::initialize`].
struct Devices<P: Platform> {
    engine: Engine<P>,
    random: Random,
    key_slot_event: KernelEvent,
    /// Whether the secure monitor has the calls of 5.0.0.
    is_modern: bool,
}

struct State<P: Platform> {
    devices: Option<Devices<P>>,
    work_buffer: WorkBuffer,
    key_slots: KeySlots,
    boot_reason: Option<BootReasonValue>,
}

/// Does the work for all services. It belongs into a `static`.
pub struct SecureMonitorManager<P: Platform> {
    platform: P,
    key_sources: KeySources,
    state: Mutex<State<P>>,
}

impl<P: Platform> fmt::Debug for SecureMonitorManager<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecureMonitorManager")
            .finish_non_exhaustive()
    }
}

impl<P: Platform> SecureMonitorManager<P> {
    pub const fn new(platform: P, key_sources: KeySources) -> Self {
        Self {
            platform,
            key_sources,
            state: Mutex::new(State {
                devices: None,
                work_buffer: WorkBuffer([0; WorkBuffer::SIZE]),
                key_slots: KeySlots::new(),
                boot_reason: None,
            }),
        }
    }

    /// Prepares the security engine. Nothing else works before.
    ///
    /// The version of the system must already be known, because it decides which calls the secure
    /// monitor has.
    ///
    /// # Panics
    ///
    /// Panics if something is missing, or on the second call.
    #[doc(alias = "Initialize")]
    #[allow(unsafe_code)]
    pub fn initialize(&'static self) {
        let mut state = self.state.lock();
        let state = &mut *state;
        assert!(state.devices.is_none(), "already initialized");

        let interrupt = self.config(ConfigItem::SECURITY_ENGINE_INTERRUPT_NUMBER);
        let interrupt = expect_success(interrupt) as i32;
        // SAFETY: The buffer is a part of `self`, which never moves.
        let engine = unsafe { Engine::new(&self.platform, interrupt, &mut state.work_buffer) };

        let mut seed = [0; Random::SEED_SIZE];
        expect_success(self.platform.generate_random_bytes(&mut seed));

        let firmware = target_firmware();
        if firmware < TargetFirmware::V2_0_0 {
            state.key_slots.allow_physical();
        }
        let key_slot_event = expect_success(KernelEvent::create(ClearMode::Manual));
        key_slot_event.signal();

        state.devices = Some(Devices {
            engine,
            random: Random::new(&seed, &[]),
            key_slot_event,
            is_modern: firmware >= TargetFirmware::V5_0_0,
        });
    }

    pub(crate) fn config(&self, item: ConfigItem) -> Result<u64> {
        // There is a command of its own for this one.
        if item == ConfigItem::PACKAGE2_HASH {
            return Err(spl::INVALID_ARGUMENT);
        }
        match (item, self.platform.config(item)) {
            // Old versions of the secure monitor do not know these.
            (ConfigItem::HARDWARE_TYPE, Err(spl::SECURE_MONITOR_INVALID_ARGUMENT)) => {
                Ok(HardwareType::ICOSA.0.into())
            }
            (ConfigItem::HARDWARE_STATE, Err(spl::SECURE_MONITOR_INVALID_ARGUMENT)) => {
                Ok(HardwareState::DEVELOPMENT.0.into())
            }
            (_, result) => result,
        }
    }

    pub(crate) fn set_config(&self, item: ConfigItem, value: u64) -> Result {
        self.platform.set_config(item, value)?;
        // This item sets the version for programs that start before it is known.
        if item == ConfigItem::EXOSPHERE_API_VERSION {
            self.platform.update_target_firmware();
        }
        Ok(())
    }

    pub(crate) fn is_development(&self) -> Result<bool> {
        let state = self.config(ConfigItem::HARDWARE_STATE)?;
        Ok(state == HardwareState::DEVELOPMENT.0.into())
    }

    pub(crate) fn package2_hash(&self, output: &mut [u8]) -> Result {
        let output = output.first_chunk_mut::<0x20>();
        let output = output.ok_or(spl::INVALID_BUFFER_SIZE)?;
        *output = bytemuck::cast(self.platform.config_values(ConfigItem::PACKAGE2_HASH)?);
        Ok(())
    }

    pub(crate) fn set_boot_reason(&self, boot_reason: BootReasonValue) -> Result {
        let mut state = self.state.lock();
        if state.boot_reason.is_some() {
            return Err(spl::BOOT_REASON_ALREADY_INITIALIZED);
        }
        state.boot_reason = Some(boot_reason);
        Ok(())
    }

    pub(crate) fn boot_reason(&self) -> Result<BootReasonValue> {
        let boot_reason = self.state.lock().boot_reason;
        boot_reason.ok_or(spl::BOOT_REASON_NOT_INITIALIZED)
    }

    pub(crate) fn generate_random_bytes(&self, output: &mut [u8]) -> Result {
        let mut state = self.state.lock();
        let random = &mut state.parts().devices.random;
        for output in output.chunks_mut(Random::MAX_REQUEST_SIZE) {
            self.fill_random(random, output)?;
        }
        Ok(())
    }

    /// Like [`Self::generate_random_bytes`], for memory of a client.
    pub(crate) fn generate_random_bytes_into(&self, mut output: OutBuffer<'_>) -> Result {
        let mut state = self.state.lock();
        let Parts {
            devices,
            work_buffer,
            ..
        } = state.parts();
        for offset in (0..output.len()).step_by(WorkBuffer::SIZE) {
            let mut output = output.skip(offset);
            let size = output.len().min(WorkBuffer::SIZE);
            let bytes = &mut work_buffer.0[..size];
            self.fill_random(&mut devices.random, bytes)?;
            output.copy_from(bytes);
        }
        Ok(())
    }

    fn fill_random(&self, random: &mut Random, output: &mut [u8]) -> Result {
        if random.generate(output, &[]) == Err(DrbgError::ReseedRequired) {
            let mut seed = [0; Random::SEED_SIZE];
            self.platform.generate_random_bytes(&mut seed)?;
            random.reseed(&seed, &[]);
            let result = random.generate(output, &[]);
            result.expect("the generator has a new seed");
        }
        Ok(())
    }

    pub(crate) fn allocate_aes_key_slot(&self, owner: Owner) -> Result<i32> {
        self.state.lock().allocate_key_slot(owner)
    }

    pub(crate) fn deallocate_aes_key_slot(&self, key_slot: i32, owner: Owner) -> Result {
        let mut state = self.state.lock();
        let slot = state.key_slots.check(key_slot, owner)?;
        state.free_key_slot(&self.platform, slot)
    }

    /// Frees all slots of a client that is gone.
    pub(crate) fn deallocate_aes_key_slots(&self, owner: Owner) {
        let mut state = self.state.lock();
        for slot in state.key_slots.owned_by(owner) {
            let _ = state.free_key_slot(&self.platform, slot);
        }
    }

    pub(crate) fn aes_key_slot_available_event(&self) -> OutCopyHandle {
        let mut state = self.state.lock();
        let event = &state.parts().devices.key_slot_event;
        event
            .readable()
            .map_or(OutCopyHandle::NONE, OutCopyHandle::Kept)
    }

    pub(crate) fn generate_aes_kek(
        &self,
        source: &KeySource,
        generation: u32,
        option: u32,
    ) -> Result<AccessKey> {
        self.platform.generate_aes_kek(source, generation, option)
    }

    /// Loads a key into a slot. The slot keeps what it needs to load the key again.
    pub(crate) fn load_aes_key(&self, key_slot: i32, owner: Owner, contents: Contents) -> Result {
        let mut state = self.state.lock();
        let slot = state.key_slots.check(key_slot, owner)?;
        state.load_key(&self.platform, slot, contents)
    }

    pub(crate) fn generate_aes_key(
        &self,
        access_key: &AccessKey,
        source: &KeySource,
    ) -> Result<AesKey> {
        let mut state = self.state.lock();
        let key_slot = state.allocate_key_slot(SERVER)?;
        let slot = state.key_slots.check(key_slot, SERVER)?;
        let contents = Contents::Key(*access_key, self.key_sources.key_generation);
        let result = state
            .load_key(&self.platform, slot, contents)
            .and_then(|()| state.decrypt_block(&self.platform, slot, &source.0));
        let _ = state.free_key_slot(&self.platform, slot);
        result.map(AesKey)
    }

    pub(crate) fn decrypt_aes_key(
        &self,
        source: &KeySource,
        generation: u32,
        option: u32,
    ) -> Result<AesKey> {
        let kek_source = &self.key_sources.aes_key_decryption;
        let access_key = self.generate_aes_kek(kek_source, generation, option)?;
        self.generate_aes_key(&access_key, source)
    }

    pub(crate) fn generate_specific_aes_key(
        &self,
        source: &KeySource,
        generation: u32,
        which: u32,
    ) -> Result<AesKey> {
        self.platform
            .generate_specific_aes_key(source, generation, which)
    }

    #[allow(unsafe_code)]
    pub(crate) fn compute_ctr<I: Transfer, O: Transfer>(
        &self,
        mut output: OutBuffer<'_, O>,
        key_slot: i32,
        owner: Owner,
        input: InBuffer<'_, I>,
        iv: &IvCtr,
    ) -> Result {
        let mut state = self.state.lock();
        let slot = state.key_slots.check(key_slot, owner)?;
        if input.is_empty() {
            return Ok(());
        }
        if input.len() > output.len() || !input.len().is_multiple_of(AES_BLOCK_SIZE) {
            return Err(spl::INVALID_BUFFER_SIZE);
        }
        let mode = aes_mode(CipherMode::Ctr, state.activate(&self.platform, slot));
        let Parts {
            devices,
            work_buffer,
            ..
        } = state.parts();
        let input = ClientMemory {
            address: input.as_ptr().expose_provenance(),
            size: input.len(),
        };
        let output = ClientMemory {
            address: output.as_mut_ptr().expose_provenance(),
            size: output.len(),
        };
        // SAFETY: Both buffers stay mapped until the end of the request, and there are no Rust
        // references to them.
        unsafe {
            devices
                .engine
                .process_memory(&self.platform, work_buffer, mode, iv, input, output)
        }
    }

    pub(crate) fn compute_cmac(&self, key_slot: i32, owner: Owner, data: &[u8]) -> Result<Cmac> {
        let mut state = self.state.lock();
        let slot = state.key_slots.check(key_slot, owner)?;
        copy_into(&mut state.work_buffer.0, data)?;
        let physical = state.activate(&self.platform, slot);
        self.platform
            .compute_cmac(physical, &state.work_buffer.0[..data.len()])
    }

    pub(crate) fn modular_exponentiate(
        &self,
        output: &mut [u8],
        base: &[u8],
        exponent: &[u8],
        modulus: &[u8],
    ) -> Result {
        if exponent.len() > RSA_SIZE {
            return Err(spl::INVALID_BUFFER_SIZE);
        }
        self.run_rsa(output, base, modulus, |base, modulus, buffer| {
            let buffer = copy_into(buffer, exponent)?;
            self.platform.modular_exponentiate(base, buffer, modulus)
        })
    }

    pub(crate) fn modular_exponentiate_with_storage_key(
        &self,
        output: &mut [u8],
        base: &[u8],
        modulus: &[u8],
        mode: StorageKeyMode,
    ) -> Result {
        self.run_rsa(output, base, modulus, |base, modulus, _| {
            self.platform
                .modular_exponentiate_with_storage_key(base, modulus, mode)
        })
    }

    /// Runs an operation on a base and a modulus, which can be shorter than a full number.
    fn run_rsa(
        &self,
        output: &mut [u8],
        base: &[u8],
        modulus: &[u8],
        start: impl FnOnce(&[u8; RSA_SIZE], &[u8; RSA_SIZE], &mut [u8]) -> Result<AsyncOperation>,
    ) -> Result {
        if output.len() > WorkBuffer::SIZE {
            return Err(spl::INVALID_BUFFER_SIZE);
        }
        let mut state = self.state.lock();
        let Parts {
            devices,
            work_buffer,
            ..
        } = state.parts();
        let (base_buffer, rest) = split_number(&mut work_buffer.0, base)?;
        let (modulus_buffer, rest) = split_number(rest, modulus)?;
        let operation = start(base_buffer, modulus_buffer, rest)?;

        let result = &mut work_buffer.0[..output.len()];
        devices
            .engine
            .finish_with_output(&self.platform, operation, result)?;
        output.copy_from_slice(result);
        Ok(())
    }

    pub(crate) fn prepare_es_device_unique_key(
        &self,
        base: &[u8],
        modulus: &[u8],
        label_digest: &[u8],
        kind: EsDeviceUniqueKeyType,
        generation: u32,
    ) -> Result<AccessKey> {
        if label_digest.len() > LABEL_DIGEST_SIZE {
            return Err(spl::INVALID_BUFFER_SIZE);
        }
        let mut key = AccessKey::default();
        self.run_rsa(&mut key.0, base, modulus, |base, modulus, _| {
            self.platform.prepare_es_device_unique_key(
                base,
                modulus,
                label_digest,
                kind,
                generation,
            )
        })?;
        Ok(key)
    }

    pub(crate) fn prepare_common_es_title_key(
        &self,
        source: &KeySource,
        generation: u32,
    ) -> Result<AccessKey> {
        self.platform
            .prepare_common_es_title_key(source, generation)
    }

    pub(crate) fn decrypt_device_unique_data(
        &self,
        output: &mut [u8],
        source: &[u8],
        access_key: &AccessKey,
        key_source: &KeySource,
        option: u32,
    ) -> Result {
        let plain_size = source.len().checked_sub(DEVICE_UNIQUE_DATA_OVERHEAD);
        let plain_size = plain_size
            .filter(|&size| size <= RSA_SIZE)
            .ok_or(spl::INVALID_BUFFER_SIZE)?;
        let mut state = self.state.lock();
        let Parts {
            devices,
            work_buffer,
            ..
        } = state.parts();
        let data = copy_into(&mut work_buffer.0, source)?;
        let plain_size = if devices.is_modern {
            let mode = DeviceUniqueDataMode(option);
            self.platform
                .decrypt_device_unique_data(data, access_key, key_source, mode)?;
            plain_size
        } else {
            self.platform
                .decrypt_device_unique_data_deprecated(data, access_key, key_source, option)?
        };
        let size = plain_size.min(data.len()).min(output.len());
        output[..size].copy_from_slice(&data[..size]);
        Ok(())
    }

    /// Hands a private key to the secure monitor, which keeps it.
    ///
    /// `deprecated` is the call for versions before 5.0.0.
    fn store_device_unique_key(
        &self,
        source: &[u8],
        access_key: &AccessKey,
        key_source: &KeySource,
        option: u32,
        deprecated: impl FnOnce(&P, &mut [u8], &AccessKey, &KeySource, u32) -> Result,
    ) -> Result {
        if source.len() > MAX_DEVICE_UNIQUE_DATA_SIZE {
            return Err(spl::INVALID_BUFFER_SIZE);
        }
        let mut state = self.state.lock();
        let Parts {
            devices,
            work_buffer,
            ..
        } = state.parts();
        let data = copy_into(&mut work_buffer.0, source)?;
        if devices.is_modern {
            let mode = DeviceUniqueDataMode(option);
            self.platform
                .decrypt_device_unique_data(data, access_key, key_source, mode)
        } else {
            deprecated(&self.platform, data, access_key, key_source, option)
        }
    }

    #[doc(alias = "DecryptAndStoreDeviceUniqueKey")]
    #[doc(alias = "DecryptAndStoreSslClientCertKey")]
    #[doc(alias = "DecryptAndStoreDrmDeviceCertKey")]
    pub(crate) fn decrypt_and_store_key(
        &self,
        source: &[u8],
        access_key: &AccessKey,
        key_source: &KeySource,
        option: u32,
    ) -> Result {
        let deprecated = P::decrypt_and_store_gc_key;
        self.store_device_unique_key(source, access_key, key_source, option, deprecated)
    }

    pub(crate) fn load_es_device_key(
        &self,
        source: &[u8],
        access_key: &AccessKey,
        key_source: &KeySource,
        option: u32,
    ) -> Result {
        let deprecated = P::load_es_device_key;
        self.store_device_unique_key(source, access_key, key_source, option, deprecated)
    }

    /// Decrypts a message of a game card and returns its size.
    pub(crate) fn decrypt_gc_message(
        &self,
        output: &mut [u8],
        base: &[u8],
        modulus: &[u8],
        label_digest: &[u8],
    ) -> Result<u32> {
        if output.len() > WorkBuffer::SIZE {
            return Err(spl::INVALID_BUFFER_SIZE);
        }
        let label_digest = label_digest
            .try_into()
            .map_err(|_| spl::INVALID_BUFFER_SIZE)?;
        let mut message = [0; RSA_SIZE];
        self.modular_exponentiate_with_storage_key(
            &mut message,
            base,
            modulus,
            StorageKeyMode::Gc,
        )?;
        if output.is_empty() {
            return Err(spl::DECRYPTION_FAILED);
        }
        match oaep::unpad::<Sha256>(output, &mut message, label_digest) {
            None | Some(0) => Err(spl::DECRYPTION_FAILED),
            Some(size) => Ok(size as u32),
        }
    }

    #[expect(clippy::too_many_arguments, reason = "the command has all of these")]
    pub(crate) fn reencrypt_device_unique_data(
        &self,
        output: &mut [u8],
        source: &[u8],
        access_key_dec: &AccessKey,
        source_dec: &KeySource,
        access_key_enc: &AccessKey,
        source_enc: &KeySource,
        option: u32,
    ) -> Result {
        if !(DEVICE_UNIQUE_DATA_OVERHEAD + 1..=MAX_DEVICE_UNIQUE_DATA_SIZE).contains(&source.len())
        {
            return Err(spl::INVALID_BUFFER_SIZE);
        }
        let mut state = self.state.lock();
        let (data, keys) = state
            .work_buffer
            .0
            .split_at_mut(MAX_DEVICE_UNIQUE_DATA_SIZE);
        let data = copy_into(data, source)?;
        // The monitor takes the addresses of the keys, so they have to be within the page too.
        let keys: &mut [[u8; 0x10]; 4] = bytemuck::from_bytes_mut(&mut keys[..0x40]);
        *keys = [
            access_key_dec.0,
            source_dec.0,
            access_key_enc.0,
            source_enc.0,
        ];
        let [access_key_dec, source_dec, access_key_enc, source_enc] = &*keys;
        self.platform.reencrypt_device_unique_data(
            data,
            bytemuck::cast_ref(access_key_dec),
            bytemuck::cast_ref(source_dec),
            bytemuck::cast_ref(access_key_enc),
            bytemuck::cast_ref(source_enc),
            option,
        )?;
        let size = output.len().min(data.len());
        output[..size].copy_from_slice(&data[..size]);
        Ok(())
    }
}

/// The state after [`SecureMonitorManager::initialize`].
struct Parts<'a, P: Platform> {
    devices: &'a mut Devices<P>,
    work_buffer: &'a mut WorkBuffer,
    key_slots: &'a mut KeySlots,
}

impl<P: Platform> State<P> {
    fn parts(&mut self) -> Parts<'_, P> {
        Parts {
            devices: self.devices.as_mut().expect("not initialized"),
            work_buffer: &mut self.work_buffer,
            key_slots: &mut self.key_slots,
        }
    }

    fn allocate_key_slot(&mut self, owner: Owner) -> Result<i32> {
        let Parts {
            devices, key_slots, ..
        } = self.parts();
        let key_slot = key_slots.allocate(owner);
        if key_slot.is_err() {
            devices.key_slot_event.clear();
        }
        key_slot
    }

    fn free_key_slot(&mut self, platform: &P, slot: Slot) -> Result {
        if let Some(physical) = self.key_slots.free(slot)? {
            clear_key(platform, physical);
        }
        self.parts().devices.key_slot_event.signal();
        Ok(())
    }

    /// Makes sure that the key of a slot is in the security engine, and returns its place there.
    fn activate(&mut self, platform: &P, slot: Slot) -> u32 {
        let (physical, missing) = self.key_slots.activate(slot);
        match missing {
            None => {}
            Some(Contents::Empty) => clear_key(platform, physical),
            Some(contents) => expect_success(load_contents(platform, physical, contents)),
        }
        physical
    }

    fn load_key(&mut self, platform: &P, slot: Slot, contents: Contents) -> Result {
        let (physical, _) = self.key_slots.activate(slot);
        if let Err(error) = load_contents(platform, physical, contents) {
            self.key_slots.deactivate();
            return Err(error);
        }
        self.key_slots.set_contents(slot, contents);
        Ok(())
    }

    fn decrypt_block(
        &mut self,
        platform: &P,
        slot: Slot,
        block: &[u8; 0x10],
    ) -> Result<[u8; 0x10]> {
        let mode = aes_mode(CipherMode::CbcDecrypt, self.activate(platform, slot));
        let Parts {
            devices,
            work_buffer,
            ..
        } = self.parts();
        devices
            .engine
            .process_block(platform, work_buffer, mode, block)
    }
}

fn load_contents<P: Platform>(platform: &P, physical: u32, contents: Contents) -> Result {
    match contents {
        Contents::Empty => {
            platform.load_aes_key(physical, &AccessKey::default(), &KeySource::default())
        }
        Contents::Key(access_key, source) => platform.load_aes_key(physical, &access_key, &source),
        Contents::Prepared(access_key) => platform.load_prepared_aes_key(physical, &access_key),
    }
}

/// Replaces a key that nobody uses any more.
#[doc(alias = "ClearPhysicalAesKeySlot")]
fn clear_key<P: Platform>(platform: &P, physical: u32) {
    let _ = load_contents(platform, physical, Contents::Empty);
}

/// Copies data to the start of a buffer and returns that part.
fn copy_into<'a>(buffer: &'a mut [u8], data: &[u8]) -> Result<&'a mut [u8]> {
    let target = buffer.get_mut(..data.len());
    let target = target.ok_or(spl::INVALID_BUFFER_SIZE)?;
    target.copy_from_slice(data);
    Ok(target)
}

/// Writes a big endian number to the start of a buffer, and returns it with the rest.
fn split_number<'a>(
    buffer: &'a mut [u8],
    number: &[u8],
) -> Result<(&'a [u8; RSA_SIZE], &'a mut [u8])> {
    let zeros = RSA_SIZE.checked_sub(number.len());
    let zeros = zeros.ok_or(spl::INVALID_BUFFER_SIZE)?;
    let (target, rest) = buffer
        .split_first_chunk_mut::<RSA_SIZE>()
        .expect("the work buffer has room for three numbers");
    target[..zeros].fill(0);
    target[zeros..].copy_from_slice(number);
    Ok((target, rest))
}
