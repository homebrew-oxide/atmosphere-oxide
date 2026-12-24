// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console that always gives the same answers.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use ams_erpt::{ErrorLog, Platform, PublicKey, Storages};
use ams_err::{ContextDescriptor, PulledContext};
use ams_fs::{
    CreateOption, Directory, DirectoryEntry, DirectoryEntryType, File, FileSystem,
    FileSystemProxyErrorInfo, GAME_CARD_CID_SIZE, GAME_CARD_DEVICE_ID_SIZE,
    GameCardErrorReportInfo, MMC_CID_SIZE, MMC_EXTENDED_CSD_SIZE, MemoryReportInfo, MmcSpeedMode,
    OpenDirectoryMode, OpenMode, OperationId, Path, ReadOption, SD_CARD_CID_SIZE, SdCardSpeedMode,
    StorageErrorInfo, WriteOption,
};
use ams_results::{Error, Result, fs, svc, time};
use ams_svc::LimitableResource;
use ams_svc_user::simulation;
use ams_time::{PosixTime, SteadyClockTimePoint};
use ams_util::{TimeSpan, Uuid};
use bytemuck::Pod;

/// The module of these errors does not matter. The description tells which call failed.
const FAILURE: u32 = 0x7D402;

pub type Files = BTreeMap<String, Vec<u8>>;

/// What the traces can change.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// Which calls about storages work.
    pub storage_mask: u32,
    pub storage_seed: u32,
    pub mmc_speed: u32,
    pub sd_card_speed: u32,
    pub log_size: usize,
    /// The number of the resource that has no limit, from one on.
    pub failing_resource: u32,
    pub error_context: Option<(u32, u32)>,
    pub has_network_time: bool,
    /// The number of writes that still work.
    pub writes: Option<u32>,
    uuid_random: u64,
    key_random: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            storage_mask: 0,
            storage_seed: 0,
            mmc_speed: 0,
            sd_card_speed: 0,
            log_size: 0,
            failing_resource: 0,
            error_context: None,
            has_network_time: true,
            writes: None,
            uuid_random: 0x1234_5678_1234_5678,
            key_random: 0x8765_4321_8765_4321,
        }
    }
}

#[derive(Debug, Default)]
pub struct State {
    pub settings: Settings,
    pub save_data: Files,
    /// The save data after the last commit.
    pub committed: Files,
    pub sd_card: Files,
}

impl State {
    fn files(&mut self, place: Place) -> &mut Files {
        match place {
            Place::SaveData => &mut self.save_data,
            Place::SdCard => &mut self.sd_card,
        }
    }
}

#[derive(Clone, Copy)]
enum Place {
    SaveData,
    SdCard,
}

/// The console below the server. It stays when the server starts again.
#[derive(Clone, Debug, Default)]
pub struct FakeConsole(Arc<Mutex<State>>);

/// Fills a buffer with bytes that the traces expect.
pub fn generate(seed: u32, buffer: &mut [u8]) {
    for (index, byte) in buffer.iter_mut().enumerate() {
        *byte = (seed as usize + index * 7 + (index >> 8) * 3) as u8;
    }
}

pub fn generated(seed: u32, size: usize) -> Vec<u8> {
    let mut bytes = vec![0; size];
    generate(seed, &mut bytes);
    bytes
}

pub fn public_key() -> PublicKey {
    let mut modulus = [0; 0x100];
    generate(0x5A, &mut modulus);
    modulus[0] |= 0x80;
    modulus[0xFF] |= 1;
    PublicKey {
        modulus,
        exponent: [1, 0, 1],
    }
}

pub fn steady_time_point() -> SteadyClockTimePoint {
    SteadyClockTimePoint {
        value: 5000 + seconds(),
        source_id: std::array::from_fn(|index| index as u8 + 1),
    }
}

fn seconds() -> i64 {
    simulation::now().as_secs()
}

fn next_random(state: &mut u64) -> u8 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state >> 32) as u8
}

impl FakeConsole {
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    fn check(&self, call: u32) -> Result<u32> {
        let Settings {
            storage_mask,
            storage_seed,
            ..
        } = self.state().settings;
        if storage_mask >> call & 1 == 0 {
            Error::check(FAILURE + (call << 9))?;
        }
        Ok(storage_seed + call)
    }

    fn info<T: Pod>(&self, call: u32) -> Result<T> {
        let mut value = T::zeroed();
        generate(self.check(call)?, bytemuck::bytes_of_mut(&mut value));
        Ok(value)
    }

    fn array<const N: usize>(&self, call: u32) -> Result<[u8; N]> {
        let mut value = [0; N];
        generate(self.check(call)?, &mut value);
        Ok(value)
    }

    fn error_log(&self, call: u32) -> Result<(StorageErrorInfo, ErrorLog)> {
        let info = self.info(call)?;
        let Settings {
            storage_seed,
            log_size,
            ..
        } = self.state().settings;
        let mut log = ErrorLog::default();
        log.size = log_size.min(log.text.len());
        generate(storage_seed + call + 100, &mut log.text[..log.size]);
        Ok((info, log))
    }

    fn file_system(&self, place: Place) -> Box<dyn FileSystem> {
        Box::new(FakeFileSystem {
            console: self.clone(),
            place,
        })
    }
}

impl Storages for FakeConsole {
    fn open_save_data(&self) -> Result<Box<dyn FileSystem>> {
        Ok(self.file_system(Place::SaveData))
    }

    fn delete_save_data(&self) -> Result {
        let mut state = self.state();
        state.save_data.clear();
        state.committed.clear();
        Ok(())
    }

    fn open_report_directory(&self) -> Result<Box<dyn FileSystem>> {
        Ok(self.file_system(Place::SdCard))
    }

    fn mmc_cid(&self) -> Result<[u8; MMC_CID_SIZE]> {
        self.array(0)
    }

    fn mmc_speed_mode(&self) -> Result<MmcSpeedMode> {
        self.check(1)?;
        Ok(MmcSpeedMode(self.state().settings.mmc_speed))
    }

    fn mmc_extended_csd(&self) -> Result<[u8; MMC_EXTENDED_CSD_SIZE]> {
        self.array(2)
    }

    fn mmc_patrol_count(&self) -> Result<u32> {
        self.info(3)
    }

    fn take_mmc_error_info(&self) -> Result<(StorageErrorInfo, ErrorLog)> {
        self.error_log(4)
    }

    fn sd_card_cid(&self) -> Result<[u8; SD_CARD_CID_SIZE]> {
        self.array(5)
    }

    fn sd_card_speed_mode(&self) -> Result<SdCardSpeedMode> {
        self.check(6)?;
        Ok(SdCardSpeedMode(self.state().settings.sd_card_speed))
    }

    fn sd_card_user_area_size(&self) -> Result<i64> {
        self.info(7)
    }

    fn sd_card_protected_area_size(&self) -> Result<i64> {
        self.info(8)
    }

    fn take_sd_card_error_info(&self) -> Result<(StorageErrorInfo, ErrorLog)> {
        self.error_log(9)
    }

    fn is_game_card_inserted(&self) -> bool {
        self.check(10).is_ok()
    }

    fn game_card_cid(&self) -> Result<[u8; GAME_CARD_CID_SIZE]> {
        self.array(11)
    }

    fn game_card_device_id(&self) -> Result<[u8; GAME_CARD_DEVICE_ID_SIZE]> {
        self.array(12)
    }

    fn game_card_error_report_info(&self) -> Result<GameCardErrorReportInfo> {
        self.info(13)
    }

    fn take_file_system_proxy_error_info(&self) -> Result<FileSystemProxyErrorInfo> {
        self.info(14)
    }

    fn take_memory_report_info(&self) -> Result<MemoryReportInfo> {
        self.info(15)
    }
}

impl Platform for FakeConsole {
    fn storages(&self) -> &dyn Storages {
        self
    }

    fn user_time(&self) -> Result<PosixTime> {
        Ok(PosixTime(1_700_000_000 + seconds()))
    }

    fn network_time(&self) -> Result<PosixTime> {
        if !self.state().settings.has_network_time {
            return Err(time::NOT_INITIALIZED);
        }
        Ok(PosixTime(1_700_000_100 + seconds()))
    }

    fn steady_time_point(&self) -> Result<SteadyClockTimePoint> {
        Ok(steady_time_point())
    }

    fn steady_clock_internal_offset(&self) -> Result<TimeSpan> {
        Ok(TimeSpan::from_millis(77_900))
    }

    fn fill_random(&self, buffer: &mut [u8]) {
        let state = &mut self.state().settings.key_random;
        buffer.fill_with(|| next_random(state));
    }

    fn new_uuid(&self) -> Uuid {
        let state = &mut self.state().settings.uuid_random;
        let mut uuid = [0; 16];
        uuid.fill_with(|| next_random(state));
        uuid[6] = uuid[6] & 0x0F | 0x40;
        uuid[8] = uuid[8] & 0x3F | 0x80;
        Uuid(uuid)
    }

    fn error_context(
        &self,
        descriptor: ContextDescriptor,
        error: Error,
        buffer: &mut [u8],
    ) -> Result<PulledContext> {
        let Some((total_size, size)) = self.state().settings.error_context else {
            Error::check(FAILURE)?;
            unreachable!()
        };
        let size = size.min(buffer.len() as u32);
        let seed = u32::from(descriptor.value()) + error.raw();
        generate(seed, &mut buffer[..size as usize]);
        let mut context = PulledContext::default();
        context.total_size = total_size;
        context.size = size;
        Ok(context)
    }

    fn resource_use(&self, resource: LimitableResource) -> Result<(i64, i64)> {
        let number = resource.0 + 1;
        if self.state().settings.failing_resource == number {
            return Err(svc::INVALID_HANDLE);
        }
        Ok((i64::from(number) * 1000, i64::from(number) * 100))
    }
}

struct FakeFileSystem {
    console: FakeConsole,
    place: Place,
}

impl FileSystem for FakeFileSystem {
    fn do_create_file(&self, path: Path<'_>, size: i64, _: CreateOption) -> Result {
        let mut state = self.console.state();
        let files = state.files(self.place);
        if files.contains_key(&path.to_string()) {
            return Err(fs::PATH_ALREADY_EXISTS);
        }
        files.insert(path.to_string(), vec![0; size as usize]);
        Ok(())
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        let removed = self
            .console
            .state()
            .files(self.place)
            .remove(&path.to_string());
        removed.map(drop).ok_or(fs::PATH_NOT_FOUND)
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        let mut state = self.console.state();
        match state.files(self.place).contains_key(&path.to_string()) {
            true => Ok(DirectoryEntryType::FILE),
            false => Err(fs::PATH_NOT_FOUND),
        }
    }

    fn do_open_file(&self, path: Path<'_>, _: OpenMode) -> Result<Box<dyn File>> {
        self.do_entry_type(path)?;
        Ok(Box::new(FakeFile {
            console: self.console.clone(),
            place: self.place,
            path: path.to_string(),
        }))
    }

    fn do_open_directory(&self, _: Path<'_>, _: OpenDirectoryMode) -> Result<Box<dyn Directory>> {
        let count = self.console.state().files(self.place).len();
        Ok(Box::new(FakeDirectory(count as i64)))
    }

    fn do_commit(&self) -> Result {
        let mut state = self.console.state();
        state.committed = state.save_data.clone();
        Ok(())
    }

    fn do_clean_directory_recursively(&self, _: Path<'_>) -> Result {
        self.console.state().files(self.place).clear();
        Ok(())
    }

    fn do_create_directory(&self, _: Path<'_>) -> Result {
        unimplemented!()
    }

    fn do_delete_directory(&self, _: Path<'_>) -> Result {
        unimplemented!()
    }

    fn do_delete_directory_recursively(&self, _: Path<'_>) -> Result {
        unimplemented!()
    }

    fn do_rename_file(&self, _: Path<'_>, _: Path<'_>) -> Result {
        unimplemented!()
    }

    fn do_rename_directory(&self, _: Path<'_>, _: Path<'_>) -> Result {
        unimplemented!()
    }
}

struct FakeDirectory(i64);

impl Directory for FakeDirectory {
    fn do_read(&self, _: &mut [DirectoryEntry]) -> Result<usize> {
        unimplemented!()
    }

    fn do_entry_count(&self) -> Result<i64> {
        Ok(self.0)
    }
}

struct FakeFile {
    console: FakeConsole,
    place: Place,
    path: String,
}

impl FakeFile {
    /// Upstream can still use a file that it deleted while it was open.
    fn with<R>(&self, access: impl FnOnce(&mut Vec<u8>) -> R) -> R {
        let mut state = self.console.state();
        access(
            state
                .files(self.place)
                .entry(self.path.clone())
                .or_default(),
        )
    }
}

impl File for FakeFile {
    fn do_read(&self, offset: i64, buffer: &mut [u8], _: ReadOption) -> Result<usize> {
        self.with(|content| {
            let content = content.get(offset as usize..).ok_or(fs::OUT_OF_RANGE)?;
            let size = content.len().min(buffer.len());
            buffer[..size].copy_from_slice(&content[..size]);
            Ok(size)
        })
    }

    fn do_write(&self, offset: i64, buffer: &[u8], _: WriteOption) -> Result {
        match &mut self.console.state().settings.writes {
            Some(0) => return Err(fs::OUT_OF_RANGE),
            Some(count) => *count -= 1,
            None => {}
        }
        self.with(|content| {
            let end = offset as usize + buffer.len();
            content.resize(content.len().max(end), 0);
            content[offset as usize..end].copy_from_slice(buffer);
        });
        Ok(())
    }

    fn do_flush(&self) -> Result {
        Ok(())
    }

    fn do_set_size(&self, size: i64) -> Result {
        self.with(|content| content.resize(size as usize, 0));
        Ok(())
    }

    fn do_size(&self) -> Result<i64> {
        Ok(self.with(|content| content.len() as i64))
    }

    fn do_operate_range(&self, _: &mut [u8], _: OperationId, _: i64, _: i64, _: &[u8]) -> Result {
        unimplemented!()
    }
}
