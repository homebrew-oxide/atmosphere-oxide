// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::marker::PhantomData;

use ams_os::{ClearMode, KernelEvent, expect_success, target_firmware};
use ams_results::{Result, spl, svc};
use ams_sf::{Interface, Session, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};
use ams_smc::{ConfigItem, HardwareState, HardwareType, RetailInteractiveDisplayState};

use crate::interface::*;
use crate::{
    AES_BLOCK_SIZE, AccessKey, AesKey, BootReasonValue, Cmac, IvCtr, KeySource, MemoryArrangement,
    SocType,
};

/// The name of the service that has all commands before 4.0.0.
const GENERAL_NAME: ServiceName = ServiceName::new("spl:");

/// One of the services, which differ in their commands.
pub trait Service: 'static {
    /// The interface since 4.0.0. Before that, the service has the same commands and more.
    type Interface: ?Sized + Interface;

    /// The name since 4.0.0.
    const NAME: ServiceName;
}

/// A service that works with keys.
pub trait CryptoService: Service {}

/// A service with [`KeySlot::load_prepared_aes_key`].
pub trait PreparedKeyService: CryptoService {
    #[doc(hidden)]
    fn load_prepared_aes_key(session: &Session, key_slot: i32, access_key: AccessKey) -> Result;
}

macro_rules! services {
    ($($(#[$meta:meta])* $name:ident: $service:literal, $interface:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug)]
        pub enum $name {}

        impl Service for $name {
            type Interface = dyn $interface;

            const NAME: ServiceName = ServiceName::new($service);
        }
    )+};
}

services! {
    /// Facts about the console, and random numbers.
    #[doc(alias = "InitializeForGeneral")]
    General: "spl:", IGeneralInterface;
    #[doc(alias = "InitializeForCrypto")]
    Crypto: "spl:mig", ICryptoInterface;
    #[doc(alias = "InitializeForSsl")]
    Ssl: "spl:ssl", ISslInterface;
    #[doc(alias = "InitializeForEs")]
    Es: "spl:es", IEsInterface;
    #[doc(alias = "InitializeForFs")]
    Fs: "spl:fs", IFsInterface;
    #[doc(alias = "InitializeForManu")]
    Manu: "spl:manu", IManuInterface;
}

impl CryptoService for Crypto {}
impl CryptoService for Ssl {}
impl CryptoService for Es {}
impl CryptoService for Fs {}
impl CryptoService for Manu {}

impl PreparedKeyService for Es {
    fn load_prepared_aes_key(session: &Session, key_slot: i32, access_key: AccessKey) -> Result {
        if target_firmware() < TargetFirmware::V4_0_0 {
            return Fs::load_prepared_aes_key(session, key_slot, access_key);
        }
        EsInterfaceClient::from(session).load_prepared_aes_key(key_slot, access_key)
    }
}

impl PreparedKeyService for Fs {
    fn load_prepared_aes_key(session: &Session, key_slot: i32, access_key: AccessKey) -> Result {
        FsInterfaceClient::from(session).load_prepared_aes_key(key_slot, access_key)
    }
}

/// A session of the service `S`.
///
/// ```no_run
/// use ams_sm::ServiceManager;
/// use ams_spl::{Crypto, IvCtr, KeySource, Spl};
///
/// # fn main() -> ams_sf::Result {
/// # let (kek_source, key_source) = (KeySource::default(), KeySource::default());
/// let spl = Spl::<Crypto>::open(&ServiceManager::open()?)?;
/// let access_key = spl.generate_aes_kek(&kek_source, 0, 0)?;
/// let slot = spl.allocate_aes_key_slot()?;
/// slot.load_aes_key(&access_key, &key_source)?;
/// let mut text = [0; 0x20];
/// slot.compute_ctr(&mut text, b"0123456789ABCDEF0123456789ABCDEF", &IvCtr([0; 0x10]))?;
/// # Ok(())
/// # }
/// ```
pub struct Spl<S> {
    session: Session,
    service: PhantomData<fn() -> S>,
}

impl<S> fmt::Debug for Spl<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Spl").field(&self.session).finish()
    }
}

impl<S: Service> Spl<S> {
    #[doc(alias = "Initialize")]
    pub fn open(services: &ServiceManager) -> Result<Self> {
        let name = match target_firmware() < TargetFirmware::V4_0_0 {
            true => GENERAL_NAME,
            false => S::NAME,
        };
        Session::new(services.get_service(name)?).map(Self::from_session)
    }

    /// Uses a session of the service that is already open.
    pub const fn from_session(session: Session) -> Self {
        Self {
            session,
            service: PhantomData,
        }
    }

    /// Returns the client for all commands of the service.
    pub fn commands(&self) -> <S::Interface as Interface>::Client<&Session> {
        From::from(&self.session)
    }

    fn general(&self) -> GeneralInterfaceClient<&Session> {
        From::from(&self.session)
    }

    #[doc(alias = "GetConfig")]
    pub fn config(&self, item: ConfigItem) -> Result<u64> {
        self.general().get_config(item.0)
    }

    #[doc(alias = "SetConfig")]
    pub fn set_config(&self, item: ConfigItem, value: u64) -> Result {
        self.general().set_config(item.0, value)
    }

    /// Returns a value that the secure monitor always knows.
    ///
    /// # Panics
    ///
    /// This and the functions for a certain item panic if there is an error.
    fn known_config(&self, item: ConfigItem) -> u64 {
        expect_success(self.config(item))
    }

    #[doc(alias = "GetConfigBool")]
    pub fn config_bool(&self, item: ConfigItem) -> bool {
        self.known_config(item) != 0
    }

    #[doc(alias = "IsDevelopment")]
    pub fn is_development(&self) -> bool {
        expect_success(self.general().is_development())
    }

    #[doc(alias = "GetMemoryArrangement")]
    pub fn memory_arrangement(&self) -> MemoryArrangement {
        MemoryArrangement::from_memory_mode(self.known_config(ConfigItem::MEMORY_MODE))
    }

    #[doc(alias = "GetHardwareType")]
    pub fn hardware_type(&self) -> HardwareType {
        HardwareType(self.known_config(ConfigItem::HARDWARE_TYPE) as u32)
    }

    #[doc(alias = "GetHardwareState")]
    pub fn hardware_state(&self) -> HardwareState {
        HardwareState(self.known_config(ConfigItem::HARDWARE_STATE) as u32)
    }

    /// Returns the generation of the processor.
    ///
    /// # Panics
    ///
    /// Also panics if the model is not one that was sold.
    #[doc(alias = "GetSocType")]
    pub fn soc_type(&self) -> SocType {
        match self.hardware_type() {
            HardwareType::ICOSA | HardwareType::COPPER => SocType::Erista,
            HardwareType::HOAG | HardwareType::IOWA | HardwareType::AULA => SocType::Mariko,
            model => panic!("unknown model {model:?}"),
        }
    }

    #[doc(alias = "GetRetailInteractiveDisplayState")]
    pub fn retail_interactive_display_state(&self) -> RetailInteractiveDisplayState {
        let state = self.known_config(ConfigItem::RETAIL_INTERACTIVE_DISPLAY_STATE);
        RetailInteractiveDisplayState(state as u32)
    }

    #[doc(alias = "GetDeviceIdLow")]
    pub fn device_id(&self) -> u64 {
        self.known_config(ConfigItem::DEVICE_ID)
    }

    #[doc(alias = "IsRecoveryBoot")]
    pub fn is_recovery_boot(&self) -> bool {
        self.config_bool(ConfigItem::IS_RECOVERY_BOOT)
    }

    #[doc(alias = "IsDevelopmentFunctionEnabled")]
    pub fn is_development_function_enabled(&self) -> bool {
        self.config_bool(ConfigItem::IS_DEVELOPMENT_FUNCTION_ENABLED)
    }

    #[doc(alias = "IsDisabledProgramVerification")]
    pub fn is_program_verification_disabled(&self) -> bool {
        self.config_bool(ConfigItem::DISABLE_PROGRAM_VERIFICATION)
    }

    #[doc(alias = "IsUsb30ForceEnabled")]
    pub fn is_usb30_force_enabled(&self) -> bool {
        self.config_bool(ConfigItem::EXOSPHERE_FORCE_ENABLE_USB30)
    }

    /// Returns the serial port for logs and its speed.
    #[doc(alias = "GetLogConfiguration")]
    pub fn log_configuration(&self) -> (u8, u32) {
        let value = self.known_config(ConfigItem::EXOSPHERE_LOG_CONFIGURATION);
        ((value >> 32) as u8, value as u32)
    }

    /// \[3.0.0+\] Tells the service why the console started. This works only once.
    #[doc(alias = "SetBootReason")]
    pub fn set_boot_reason(&self, boot_reason: BootReasonValue) -> Result {
        self.general().set_boot_reason(boot_reason)
    }

    /// \[3.0.0+\]
    #[doc(alias = "GetBootReason")]
    pub fn boot_reason(&self) -> Result<BootReasonValue> {
        self.general().get_boot_reason()
    }

    /// Fills a buffer that is not larger than the pointer buffer of the service, 0x800 bytes. The
    /// service [`Random`] has no such limit.
    #[doc(alias = "GenerateRandomBytes")]
    pub fn generate_random_bytes(&self, output: &mut [u8]) -> Result {
        self.general().generate_random_bytes(output)
    }
}

impl<S: CryptoService> Spl<S> {
    fn crypto(&self) -> CryptoInterfaceClient<&Session> {
        From::from(&self.session)
    }

    /// Runs `f` again whenever a key slot becomes free, until it does not need one more.
    #[doc(alias = "WaitAvailableKeySlotAndExecute")]
    fn wait_for_key_slot<T>(&self, f: impl Fn() -> Result<T>) -> Result<T> {
        let mut event = None;
        loop {
            match f() {
                Err(spl::NO_AVAILABLE_KEY_SLOT) => {}
                result => return result,
            }
            let event = match &event {
                Some(event) => event,
                None => event.insert(self.key_slot_available_event()?),
            };
            event.wait();
        }
    }

    #[doc(alias = "GetAesKeySlotAvailableEvent")]
    fn key_slot_available_event(&self) -> Result<KernelEvent> {
        let handle = self.crypto().get_aes_key_slot_available_event()?;
        let handle = handle.ok_or(svc::INVALID_HANDLE)?;
        Ok(KernelEvent::from_handles(
            Some(handle),
            None,
            ClearMode::Manual,
        ))
    }

    /// Takes a key slot, and waits until one is free.
    #[doc(alias = "AllocateAesKeySlot")]
    pub fn allocate_aes_key_slot(&self) -> Result<KeySlot<'_, S>> {
        let index = self.wait_for_key_slot(|| self.crypto().allocate_aes_key_slot())?;
        Ok(KeySlot { spl: self, index })
    }

    /// Decrypts a key for encryption keys. The result is only good until the next boot.
    #[doc(alias = "GenerateAesKek")]
    pub fn generate_aes_kek(
        &self,
        key_source: &KeySource,
        generation: i32,
        option: u32,
    ) -> Result<AccessKey> {
        self.crypto()
            .generate_aes_kek(*key_source, generation as u32, option)
    }

    /// Decrypts a key that the program uses itself. Waits until a key slot is free.
    #[doc(alias = "GenerateAesKey")]
    pub fn generate_aes_key(
        &self,
        access_key: &AccessKey,
        key_source: &KeySource,
    ) -> Result<AesKey> {
        self.wait_for_key_slot(|| self.crypto().generate_aes_key(*access_key, *key_source))
    }

    /// Decrypts a key with a key that the service has. Waits until a key slot is free.
    #[doc(alias = "DecryptAesKey")]
    pub fn decrypt_aes_key(
        &self,
        key_source: &KeySource,
        generation: i32,
        option: u32,
    ) -> Result<AesKey> {
        self.wait_for_key_slot(|| {
            self.crypto()
                .decrypt_aes_key(*key_source, generation as u32, option)
        })
    }
}

impl Spl<Fs> {
    #[doc(alias = "GenerateSpecificAesKey")]
    pub fn generate_specific_aes_key(
        &self,
        key_source: &KeySource,
        generation: i32,
        which: u32,
    ) -> Result<AesKey> {
        self.commands()
            .generate_specific_aes_key(*key_source, generation as u32, which)
    }

    /// \[5.0.0+\] Returns the hash of the package with the kernel, which the secure monitor only
    /// tells in recovery mode.
    #[doc(alias = "GetPackage2Hash")]
    pub fn package2_hash(&self) -> Result<[u8; 0x20]> {
        let mut hash = [0; 0x20];
        self.commands().get_package2_hash(&mut hash)?;
        Ok(hash)
    }
}

impl Spl<Es> {
    /// \[2.0.0+\] Prepares the key of a title that is the same on every console, for
    /// [`KeySlot::load_prepared_aes_key`].
    #[doc(alias = "PrepareCommonEsTitleKey")]
    pub fn prepare_common_es_title_key(
        &self,
        key_source: &KeySource,
        generation: i32,
    ) -> Result<AccessKey> {
        if target_firmware() < TargetFirmware::V3_0_0 {
            return DeprecatedGeneralInterfaceClient::from(&self.session)
                .prepare_common_es_title_key_deprecated(*key_source);
        }
        self.commands()
            .prepare_common_es_title_key(*key_source, generation as u32)
    }
}

/// A place for a key in the security engine, which is free again on drop.
///
/// The service has fewer real places than it gives out, so another key may take it over in between.
/// The service then loads the key again.
pub struct KeySlot<'a, S: CryptoService> {
    spl: &'a Spl<S>,
    index: i32,
}

impl<S: CryptoService> fmt::Debug for KeySlot<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("KeySlot").field(&self.index).finish()
    }
}

impl<S: CryptoService> KeySlot<'_, S> {
    /// Returns the number that the service uses.
    pub const fn index(&self) -> i32 {
        self.index
    }

    /// Decrypts a key into the slot.
    #[doc(alias = "LoadAesKey")]
    pub fn load_aes_key(&self, access_key: &AccessKey, key_source: &KeySource) -> Result {
        self.spl
            .crypto()
            .load_aes_key(self.index, *access_key, *key_source)
    }

    /// Encrypts or decrypts data in counter mode.
    ///
    /// # Panics
    ///
    /// Panics if `output` is shorter than `input`.
    #[doc(alias = "ComputeCtr")]
    pub fn compute_ctr(&self, output: &mut [u8], input: &[u8], iv: &IvCtr) -> Result {
        let output = &mut output[..input.len()];
        if target_firmware() < TargetFirmware::V2_0_0 {
            return DeprecatedGeneralInterfaceClient::from(&self.spl.session)
                .compute_ctr_deprecated(output, self.index, input, *iv);
        }
        self.spl
            .crypto()
            .compute_ctr(output, self.index, input, *iv)
    }

    /// Computes the authentication code of up to 0x800 bytes.
    pub fn compute_cmac(&self, input: &[u8]) -> Result<Cmac> {
        self.spl.crypto().compute_cmac(self.index, input)
    }
}

impl<S: PreparedKeyService> KeySlot<'_, S> {
    /// Loads the key of a title into the slot. `es` has this since 6.0.0, and before 4.0.0.
    #[doc(alias = "LoadPreparedAesKey")]
    pub fn load_prepared_aes_key(&self, access_key: &AccessKey) -> Result {
        S::load_prepared_aes_key(&self.spl.session, self.index, *access_key)
    }
}

impl<S: CryptoService> Drop for KeySlot<'_, S> {
    #[doc(alias = "DeallocateAesKeySlot")]
    fn drop(&mut self) {
        // If this fails, the service frees the slot with the session.
        let _ = self.spl.crypto().deallocate_aes_key_slot(self.index);
    }
}

/// A session of `csrng`, the service for random numbers.
#[derive(Debug)]
pub struct Random(RandomInterfaceClient<Session>);

impl Random {
    pub const NAME: ServiceName = ServiceName::new("csrng");

    #[doc(alias = "csrngInitialize")]
    pub fn open(services: &ServiceManager) -> Result<Self> {
        Session::new(services.get_service(Self::NAME)?).map(Self::from_session)
    }

    /// Uses a session of the service that is already open.
    pub fn from_session(session: Session) -> Self {
        Self(session.into())
    }

    /// Fills a buffer with random bytes that are good enough for keys.
    #[doc(alias = "csrngGetRandomBytes")]
    pub fn fill(&self, output: &mut [u8]) -> Result {
        self.0.generate_random_bytes(output)
    }
}

const _: () = assert!(AES_BLOCK_SIZE == size_of::<IvCtr>());
