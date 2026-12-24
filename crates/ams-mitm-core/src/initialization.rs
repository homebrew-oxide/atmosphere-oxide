// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Prepares what the modules share.

use alloc::boxed::Box;
use alloc::vec::Vec;

use ams_common::TargetFirmware;
use ams_crypto::clear;
use ams_diag::log;
use ams_emummc_api::Emummc;
use ams_fs::{DirectoryEntryType, File, FileSystem, OpenMode, Path, PathBuf, PathFlags};
use ams_os::thread::{ThreadStorage, system};
use ams_os::{ClearMode, Event, Mutex, expect_success, target_firmware};
use ams_results::{Result, fs};
use ams_spl::KeySource;

use crate::console::set_console;
use crate::{Console, console, prodinfo, reboot, sd_card, settings};

/// What the keys of the partitions on the internal storage come from.
#[derive(Clone, Copy)]
pub struct BisKeySources {
    #[doc(alias = "BisKekSource")]
    pub kek: [u8; 0x10],
    /// Two keys for each of the four kinds of partitions.
    #[doc(alias = "BisKeySources")]
    pub keys: [u8; 0x80],
}

impl core::fmt::Debug for BisKeySources {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BisKeySources").finish_non_exhaustive()
    }
}

static KEY_SOURCES: Mutex<Option<BisKeySources>> = Mutex::new(None);

static INITIALIZED: Event = Event::new(false, ClearMode::Manual);

/// Open files, so that no program can change them while the system runs.
static PROTECTED_FILES: Mutex<Vec<Box<dyn File>>> = Mutex::new(Vec::new());

/// Derives the keys of all partitions, for somebody who has to repair the console.
fn bis_keys(console: &dyn Console, sources: &BisKeySources) -> Result<[u8; 0x80]> {
    let generation = match target_firmware() >= TargetFirmware::V5_0_0 {
        true => expect_success(console.device_unique_key_generation()) as i32,
        false => 0,
    };
    let kek = KeySource(sources.kek);
    let (key_sources, _) = sources.keys.as_chunks::<0x10>();
    let mut keys = [0; 0x80];
    for (index, (key, &source)) in keys.chunks_mut(0x10).zip(key_sources).enumerate() {
        let (partition, which) = (index / 2, index as u32 % 2);
        let source = KeySource(source);
        let result = if partition == 0 {
            console.generate_specific_aes_key(&source, generation, which)?
        } else {
            let option = match partition == 3 && console.is_recovery_boot() {
                true => 4,
                false => 1,
            };
            let access_key = console.generate_aes_kek(&kek, generation, option)?;
            console.generate_aes_key(&access_key, &source)?
        };
        key.copy_from_slice(&result.0);
    }
    Ok(keys)
}

#[doc(alias = "GetBackupFileName")]
fn save_bis_keys(
    console: &dyn Console,
    file_system: &dyn FileSystem,
    sources: &BisKeySources,
    device: &str,
) -> Result<Box<dyn File>> {
    let separator = if device.is_empty() { "" } else { "_" };
    let name = format_args!("automatic_backups/{device}{separator}BISKEYS.bin");
    let path = sd_card::atmosphere_path(name)?;
    let mut keys = expect_success(bis_keys(console, sources));
    let result = sd_card::save(file_system, path.as_path(), &keys);
    clear(&mut keys);
    result
}

/// Keeps a file open if that works.
fn protect(what: &str, file: Result<Box<dyn File>>) {
    match file {
        Ok(file) => PROTECTED_FILES.lock().push(file),
        Err(error) => log!("cannot protect {what}: {error}"),
    }
}

fn open(file_system: &dyn FileSystem, path: Path<'_>) -> Result<Box<dyn File>> {
    file_system.open_file(path, OpenMode::READ)
}

/// Returns the path of something in a folder. The names of folders do not have to be ASCII.
fn child(folder: &[u8], name: &str) -> Result<PathBuf> {
    PathBuf::new(
        &[folder, b"/", name.as_bytes()].concat(),
        PathFlags::empty(),
    )
}

/// Saves what is needed to repair the console, and protects the files of Atmosphère.
#[doc(alias = "CreateAutomaticBackups")]
fn create_backups(console: &dyn Console, file_system: &dyn FileSystem, sources: &BisKeySources) {
    if let Ok(path) = sd_card::atmosphere_path("automatic_backups") {
        // An error that matters comes back with the files.
        let _ = file_system.create_directory(path.as_path());
    }
    let device = prodinfo::save_backup_and_wipe(console, file_system);
    protect(
        "the backup of the keys",
        save_bis_keys(console, file_system, sources, &device),
    );

    // An update of only one of these while the system runs would leave versions that do not match.
    for path in ["/atmosphere/package3", "/atmosphere/stratosphere.romfs"] {
        protect(path, open(file_system, Path::from_static(path)));
    }
}

fn entry_type(file_system: &dyn FileSystem, path: &PathBuf) -> Result<Option<DirectoryEntryType>> {
    match file_system.entry_type(path.as_path()) {
        Ok(entry_type) => Ok(Some(entry_type)),
        Err(fs::PATH_NOT_FOUND) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Moves the keys of the SD card back to where they belong. An old release put them into a folder
/// `Nintendo` inside of the folder of an emulated eMMC.
///
/// The wrong folder only goes away when nothing in it is needed any more.
fn repair_nintendo_folder(file_system: &dyn FileSystem, emummc: &Emummc) -> Result {
    let folder = emummc.nintendo_path();
    let wrong = child(folder, "Nintendo")?;
    if entry_type(file_system, &wrong)? != Some(DirectoryEntryType::DIRECTORY) {
        return Ok(());
    }

    let contents = child(folder, "Contents")?;
    let _ = file_system.create_directory(contents.as_path());
    for name in ["private", "private1"] {
        let old = child(wrong.as_path().as_bytes(), &["Contents/", name].concat())?;
        let new = child(contents.as_path().as_bytes(), name)?;
        let is_file = |path| -> Result<bool> {
            Ok(entry_type(file_system, path)? == Some(DirectoryEntryType::FILE))
        };
        if is_file(&old)? && !is_file(&new)? {
            file_system.rename_file(old.as_path(), new.as_path())?;
        }
    }
    file_system.delete_directory_recursively(wrong.as_path())
}

#[doc(alias = "InitializeThreadFunc")]
fn initialize(sources: &BisKeySources) {
    let console = console();
    let file_system = sd_card::open();
    if let Err(error) = reboot::load_reboot_payload(console, &*file_system) {
        log!("no reboot payload: {error}");
    }
    create_backups(console, &*file_system, sources);

    if let Some(emummc) = console.emummc() {
        if let Some(path) = emummc.file_path() {
            let image = child(path, "eMMC").and_then(|path| open(&*file_system, path.as_path()));
            protect("the emulated eMMC", image);
        }
        if let Err(error) = repair_nintendo_folder(&*file_system, &emummc) {
            log!("cannot repair the folder of the emulated eMMC: {error}");
        }
    }

    settings::initialize(console, &*file_system);
    reboot::detect_preferred_reboot_type(console);
    INITIALIZED.signal();
}

/// Sets the console that the program runs on. The program does this before anything else.
pub fn set_up(console: &'static dyn Console, key_sources: BisKeySources) {
    set_console(console);
    *KEY_SOURCES.lock() = Some(key_sources);
}

/// Reads the calibration data, and starts a thread that does the rest once the SD card is there.
///
/// # Panics
///
/// Panics before [`set_up`], or when it was called already.
#[doc(alias = "StartInitialize")]
pub fn start_initialize() {
    static THREAD: ThreadStorage<0x4000> = ThreadStorage::new();
    let sources = KEY_SOURCES.lock().take().expect("nothing to start");
    prodinfo::initialize(console());
    let options = system::MITM_INITIALIZE_THREAD.options();
    let thread = expect_success(THREAD.spawn(&options, move || initialize(&sources)));
    // The program never ends, so nobody waits for the thread.
    core::mem::forget(thread);
}

/// Returns whether the SD card and the settings can be used.
#[doc(alias = "IsInitialized")]
pub fn is_initialized() -> bool {
    INITIALIZED.try_wait()
}

/// Waits until the SD card and the settings can be used.
#[doc(alias = "WaitInitialized")]
pub fn wait_initialized() {
    INITIALIZED.wait();
}
