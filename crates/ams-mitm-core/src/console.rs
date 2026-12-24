// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::sync::atomic::AtomicU64;

use ams_cfg::SdCardAccess;
use ams_common::Version;
use ams_emummc_api::Emummc;
use ams_fs::Storage;
use ams_ncm_types::SystemDataId;
use ams_os::Mutex;
use ams_results::Result;
use ams_spl::{AccessKey, AesKey, KeySource};

/// Where the console goes when it restarts at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebootTarget {
    /// The recovery mode of the processor.
    Rcm,
    /// The program in the internal memory of the processor.
    IramPayload,
    /// The same program, which shows the report about a crash next to it.
    FatalError,
    /// A normal start, through the power chip.
    Pmic,
}

/// What the program needs from the console and its secure monitor.
pub trait Console: SdCardAccess + Sync {
    fn emummc(&self) -> Option<Emummc>;

    /// Opens the partition with the calibration data.
    fn open_calibration_binary(&self) -> Result<Box<dyn Storage>>;

    /// Opens the image of data that are a part of the system.
    fn open_system_data(&self, data_id: SystemDataId) -> Result<Arc<dyn Storage>>;

    /// Returns the release that the secure monitor belongs to.
    fn atmosphere_version(&self) -> Version;

    fn should_blank_prodinfo(&self) -> bool;

    fn should_allow_writes_to_prodinfo(&self) -> bool;

    fn device_id(&self) -> u64;

    /// Returns numbers that a program cannot guess.
    fn entropy(&self) -> Result<[u64; 3]>;

    fn device_unique_key_generation(&self) -> Result<u64>;

    fn is_recovery_boot(&self) -> bool;

    fn is_mariko(&self) -> bool;

    fn is_usb30_force_enabled(&self) -> bool;

    fn generate_aes_kek(
        &self,
        source: &KeySource,
        generation: i32,
        option: u32,
    ) -> Result<AccessKey>;

    fn generate_aes_key(&self, access_key: &AccessKey, source: &KeySource) -> Result<AesKey>;

    fn generate_specific_aes_key(
        &self,
        source: &KeySource,
        generation: i32,
        which: u32,
    ) -> Result<AesKey>;

    /// Copies data to the internal memory of the processor. The data must not cross a page.
    fn copy_to_iram(&self, address: u64, data: &[u8]) -> Result;

    fn force_reboot(&self, target: RebootTarget);

    fn force_shutdown(&self);

    /// Tells the secure monitor which program the kernel starts after a crash. Only the first call
    /// has an effect, but the program can change later.
    fn register_reboot_payload(&self, payload: &'static [AtomicU64]);
}

static CONSOLE: Mutex<Option<&'static dyn Console>> = Mutex::new(None);

pub(crate) fn set_console(console: &'static dyn Console) {
    *CONSOLE.lock() = Some(console);
}

/// Returns the console that the program runs on.
///
/// # Panics
///
/// Panics before [`set_up`](crate::set_up).
pub fn console() -> &'static dyn Console {
    CONSOLE.lock().expect("no console")
}

#[cfg(target_os = "horizon")]
mod horizon {
    use ams_common::TargetFirmware;
    use ams_fs::{BisPartitionId, FileSystem};
    use ams_fs_client::{RemoteFileSystem, RemoteStorage, file_system_proxy, open_data_storage};
    use ams_ncm_types::StorageId;
    use ams_os::{Mutex, expect_success, system_tick, target_firmware};
    use ams_results::svc;
    use ams_runtime::exosphere;
    use ams_sm::{ServiceManager, ServiceName};
    use ams_smc::ConfigItem;
    use ams_spl::smc::{self, SecureMonitor};
    use ams_spl::{Fs, SocType, Spl};
    use ams_svc::{Handle, InfoType};
    use ams_svc_user::info;

    use super::*;

    /// The console that the program runs on.
    #[derive(Clone, Copy, Debug)]
    pub struct Horizon;

    impl Horizon {
        /// Returns the only session of the program with `spl:fs`.
        ///
        /// The service has three, and one belongs to the file system service. A session that was
        /// closed counts until the service sees it, so a new one for every call can fail.
        pub fn spl() -> Result<&'static Spl<Fs>> {
            static SPL: Mutex<Option<&'static Spl<Fs>>> = Mutex::new(None);

            let mut session = SPL.lock();
            if let Some(spl) = *session {
                return Ok(spl);
            }
            let spl = Spl::open(&ServiceManager::open()?)?;
            Ok(session.insert(Box::leak(Box::new(spl))))
        }
    }

    impl SdCardAccess for Horizon {
        fn has_service(&self, name: ServiceName) -> Result<bool> {
            ServiceManager::open()?.has_service(name)
        }

        fn wait_service(&self, name: ServiceName) -> Result {
            ServiceManager::open()?.wait_service(name)
        }

        fn open_sd_card(&self) -> Result<Arc<dyn FileSystem>> {
            let client = file_system_proxy().open_sd_card_file_system()?;
            let client = client.ok_or(svc::INVALID_HANDLE)?;
            Ok(Arc::new(RemoteFileSystem::from(client)))
        }
    }

    impl Console for Horizon {
        fn emummc(&self) -> Option<Emummc> {
            ams_emummc_api::emummc()
        }

        fn open_calibration_binary(&self) -> Result<Box<dyn Storage>> {
            let client =
                file_system_proxy().open_bis_storage(BisPartitionId::CALIBRATION_BINARY)?;
            let client = client.ok_or(svc::INVALID_HANDLE)?;
            Ok(Box::new(RemoteStorage::from(client)))
        }

        fn open_system_data(&self, data_id: SystemDataId) -> Result<Arc<dyn Storage>> {
            let storage = open_data_storage(data_id.into(), StorageId::BUILT_IN_SYSTEM)?;
            Ok(Arc::new(storage))
        }

        fn atmosphere_version(&self) -> Version {
            exosphere::api_info().version()
        }

        fn should_blank_prodinfo(&self) -> bool {
            exosphere::should_blank_prodinfo()
        }

        fn should_allow_writes_to_prodinfo(&self) -> bool {
            exosphere::should_allow_writes_to_prodinfo()
        }

        fn device_id(&self) -> u64 {
            exosphere::device_id()
        }

        #[doc(alias = "GetRandomEntropy")]
        fn entropy(&self) -> Result<[u64; 3]> {
            let tick = system_tick().0 as u64;
            let alias = info(InfoType::ALIAS_REGION_ADDRESS, Handle::CURRENT_PROCESS, 0)?;
            let random = if target_firmware() >= TargetFirmware::V2_0_0 {
                let index = (tick ^ alias >> 24) & 3;
                info(InfoType::RANDOM_ENTROPY, Handle::INVALID, index)?
            } else {
                system_tick().0 as u64
            };
            Ok([tick, alias, random])
        }

        fn device_unique_key_generation(&self) -> Result<u64> {
            Self::spl()?.config(ConfigItem::DEVICE_UNIQUE_KEY_GENERATION)
        }

        fn is_recovery_boot(&self) -> bool {
            expect_success(Self::spl()).is_recovery_boot()
        }

        fn is_mariko(&self) -> bool {
            expect_success(Self::spl()).soc_type() == SocType::Mariko
        }

        fn is_usb30_force_enabled(&self) -> bool {
            expect_success(Self::spl()).is_usb30_force_enabled()
        }

        fn generate_aes_kek(
            &self,
            source: &KeySource,
            generation: i32,
            option: u32,
        ) -> Result<AccessKey> {
            Self::spl()?.generate_aes_kek(source, generation, option)
        }

        fn generate_aes_key(&self, access_key: &AccessKey, source: &KeySource) -> Result<AesKey> {
            Self::spl()?.generate_aes_key(access_key, source)
        }

        fn generate_specific_aes_key(
            &self,
            source: &KeySource,
            generation: i32,
            which: u32,
        ) -> Result<AesKey> {
            Self::spl()?.generate_specific_aes_key(source, generation, which)
        }

        fn copy_to_iram(&self, address: u64, data: &[u8]) -> Result {
            exosphere::copy_to_iram(address, data)
        }

        fn force_reboot(&self, target: RebootTarget) {
            exosphere::force_reboot(match target {
                RebootTarget::Rcm => exosphere::RebootTarget::Rcm,
                RebootTarget::IramPayload => exosphere::RebootTarget::IramPayload,
                RebootTarget::FatalError => exosphere::RebootTarget::FatalError,
                RebootTarget::Pmic => exosphere::RebootTarget::Pmic,
            });
        }

        fn force_shutdown(&self) {
            exosphere::force_shutdown();
        }

        #[allow(unsafe_code)]
        fn register_reboot_payload(&self, payload: &'static [AtomicU64]) {
            let mut registers = [0; ams_smc::REGISTER_COUNT];
            registers[0] = ams_smc::Function::SET_CONFIG.0.into();
            registers[1] = ConfigItem::EXOSPHERE_PAYLOAD_ADDRESS.0.into();
            registers[2] = payload.as_ptr().expose_provenance() as u64;
            // SAFETY: The memory stays valid, and the monitor and the kernel only read it. The
            // program changes it with atomic operations.
            unsafe { smc::Console.call(&mut registers) };
            // The monitor refuses all calls but the first one.
        }
    }
}

#[cfg(target_os = "horizon")]
pub use horizon::Horizon;
