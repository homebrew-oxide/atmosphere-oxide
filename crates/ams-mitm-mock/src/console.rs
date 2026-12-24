// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::collections::BTreeMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ams_cfg::SdCardAccess;
use ams_common::Version;
use ams_crypto::sha256;
use ams_emummc_api::Emummc;
use ams_fs::{FileSystem, MemoryStorage, Storage};
use ams_fs_mock::MockFileSystem;
use ams_mitm_core::{BisKeySources, Console, RebootTarget};
use ams_ncm_types::SystemDataId;
use ams_results::{Error, Result, fs};
use ams_sm::ServiceName;
use ams_spl::smc::{EmummcPaths, Registers, SecureMonitor};
use ams_spl::{AccessKey, AesKey, KeySource};

pub const KEY_SOURCES: BisKeySources = BisKeySources {
    kek: [0x11; 0x10],
    keys: [0x22; 0x80],
};

const IRAM_BASE: u64 = 0x4000_0000;
const IRAM_SIZE: usize = 0x4_0000;

/// The partition with the calibration data ends after the encrypted copy.
const CALIBRATION_SIZE: usize = (3 << 20) + 0xC000;

#[derive(Debug, Default)]
struct State {
    iram: Vec<u8>,
    reboots: Vec<RebootTarget>,
    shutdowns: usize,
    payload: Option<&'static [AtomicU64]>,
}

/// A console in memory. Change the fields before the test starts.
#[derive(Debug)]
pub struct MockConsole {
    pub sd_card: MockFileSystem,
    /// What happens instead when somebody opens the SD card.
    pub sd_card_error: Option<Error>,
    pub calibration: Arc<MemoryStorage<Vec<u8>>>,
    /// The images of data that are a part of the system.
    pub system_data: BTreeMap<SystemDataId, Vec<u8>>,
    pub emummc: Option<Emummc>,
    pub blanks_prodinfo: bool,
    pub allows_writes_to_prodinfo: bool,
    pub device_id: u64,
    pub is_mariko: bool,
    pub is_recovery_boot: bool,
    pub is_usb30_force_enabled: bool,
    state: Mutex<State>,
}

impl Default for MockConsole {
    fn default() -> Self {
        Self::new()
    }
}

impl MockConsole {
    pub fn new() -> Self {
        Self {
            sd_card: MockFileSystem::new(),
            sd_card_error: None,
            calibration: Arc::new(MemoryStorage::new(vec![0; CALIBRATION_SIZE])),
            system_data: BTreeMap::new(),
            emummc: None,
            blanks_prodinfo: false,
            allows_writes_to_prodinfo: false,
            device_id: 0,
            is_mariko: false,
            is_recovery_boot: false,
            is_usb30_force_enabled: false,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the internal memory of the processor, or nothing if it was never used.
    pub fn iram(&self) -> Vec<u8> {
        self.state().iram.clone()
    }

    /// Returns where the console restarted to so far.
    pub fn reboots(&self) -> Vec<RebootTarget> {
        self.state().reboots.clone()
    }

    pub fn shutdowns(&self) -> usize {
        self.state().shutdowns
    }

    /// Returns what the kernel starts after a crash.
    pub fn reboot_payload(&self) -> Option<&'static [AtomicU64]> {
        self.state().payload
    }
}

fn derive(parts: &[&[u8]]) -> [u8; 0x10] {
    let [key, _]: [[u8; 0x10]; 2] = split(sha256(&parts.concat()));
    key
}

fn split(hash: [u8; 0x20]) -> [[u8; 0x10]; 2] {
    let (halves, _) = hash.as_chunks();
    [halves[0], halves[1]]
}

impl SdCardAccess for MockConsole {
    fn has_service(&self, _: ServiceName) -> Result<bool> {
        Ok(true)
    }

    fn wait_service(&self, _: ServiceName) -> Result {
        Ok(())
    }

    fn open_sd_card(&self) -> Result<Arc<dyn FileSystem>> {
        match self.sd_card_error {
            Some(error) => Err(error),
            None => Ok(Arc::new(self.sd_card.clone())),
        }
    }
}

impl Console for MockConsole {
    fn emummc(&self) -> Option<Emummc> {
        self.emummc
    }

    fn open_calibration_binary(&self) -> Result<Box<dyn Storage>> {
        Ok(Box::new(self.calibration.clone()))
    }

    fn open_system_data(&self, data_id: SystemDataId) -> Result<Arc<dyn Storage>> {
        let image = self.system_data.get(&data_id).ok_or(fs::TARGET_NOT_FOUND)?;
        Ok(Arc::new(MemoryStorage::new(image.clone())))
    }

    fn atmosphere_version(&self) -> Version {
        Version::new(1, 2, 3)
    }

    fn should_blank_prodinfo(&self) -> bool {
        self.blanks_prodinfo
    }

    fn should_allow_writes_to_prodinfo(&self) -> bool {
        self.allows_writes_to_prodinfo
    }

    fn device_id(&self) -> u64 {
        self.device_id
    }

    fn entropy(&self) -> Result<[u64; 3]> {
        Ok([1, 2, 3])
    }

    fn device_unique_key_generation(&self) -> Result<u64> {
        Ok(5)
    }

    fn is_recovery_boot(&self) -> bool {
        self.is_recovery_boot
    }

    fn is_mariko(&self) -> bool {
        self.is_mariko
    }

    fn is_usb30_force_enabled(&self) -> bool {
        self.is_usb30_force_enabled
    }

    fn generate_aes_kek(
        &self,
        source: &KeySource,
        generation: i32,
        option: u32,
    ) -> Result<AccessKey> {
        let parts = [
            &source.0[..],
            &generation.to_le_bytes(),
            &option.to_le_bytes(),
        ];
        Ok(AccessKey(derive(&parts)))
    }

    fn generate_aes_key(&self, access_key: &AccessKey, source: &KeySource) -> Result<AesKey> {
        Ok(AesKey(derive(&[&access_key.0, &source.0])))
    }

    fn generate_specific_aes_key(
        &self,
        source: &KeySource,
        generation: i32,
        which: u32,
    ) -> Result<AesKey> {
        let parts = [
            &source.0[..],
            &generation.to_le_bytes(),
            &which.to_le_bytes(),
        ];
        Ok(AesKey(derive(&parts)))
    }

    fn copy_to_iram(&self, address: u64, data: &[u8]) -> Result {
        let source = data.as_ptr().addr();
        assert_eq!(source / 0x1000, (source + data.len() - 1) / 0x1000);
        let offset = (address - IRAM_BASE) as usize;
        let mut state = self.state();
        state.iram.resize(IRAM_SIZE, 0);
        state.iram[offset..][..data.len()].copy_from_slice(data);
        Ok(())
    }

    fn force_reboot(&self, target: RebootTarget) {
        self.state().reboots.push(target);
    }

    fn force_shutdown(&self) {
        self.state().shutdowns += 1;
    }

    fn register_reboot_payload(&self, payload: &'static [AtomicU64]) {
        self.state().payload.get_or_insert(payload);
    }
}

struct Monitor {
    id: u32,
}

impl SecureMonitor for Monitor {
    #[allow(unsafe_code)]
    unsafe fn call(&self, registers: &mut Registers) {
        let magic = u32::from_le_bytes(*b"EFS0");
        *registers = [0, u64::from(magic) | 1 << 32, self.id.into(), 0, 0, 0, 0, 0];
    }
}

/// Returns an eMMC that is redirected to a partition of the SD card. Its folder is
/// `/emummc/Nintendo_` with the ID in four hexadecimal digits.
pub fn emummc_partition(id: u32) -> Emummc {
    Emummc::read(&Monitor { id }, &mut { EmummcPaths::EMPTY }).unwrap()
}
