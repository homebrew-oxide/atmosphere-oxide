// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Files on the SD card.
//!
//! ```no_run
//! use ams_fs::OpenMode;
//! use ams_mitm_core::sd_card;
//! use ams_ncm_types::ProgramId;
//!
//! let path = sd_card::contents_path(ProgramId(0x0100_0000_0000_1000), "romfs.bin")?;
//! let file = sd_card::file_system()?.open_file(path.as_path(), OpenMode::READ)?;
//! # Ok::<(), ams_results::Error>(())
//! ```

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt::Display;

use ams_cfg::{SdCard, SdCardAccess};
use ams_diag::log;
use ams_fs::{
    CreateOption, Directory, DirectoryEntryType, File, FileSystem, OpenDirectoryMode, OpenMode,
    Path, PathBuf, PathFlags, WriteOption,
};
use ams_ncm_types::ProgramId;
use ams_os::Mutex;
use ams_results::{Error, Result, fs};
use ams_sm::ServiceName;

use crate::console;

/// Opens the SD card of the [`Console`](crate::Console).
#[derive(Clone, Copy, Debug)]
pub struct Access;

impl SdCardAccess for Access {
    fn has_service(&self, name: ServiceName) -> Result<bool> {
        console().has_service(name)
    }

    fn wait_service(&self, name: ServiceName) -> Result {
        console().wait_service(name)
    }

    fn open_sd_card(&self) -> Result<Arc<dyn FileSystem>> {
        Ok(console().open_sd_card().unwrap_or_else(|error| {
            log!("cannot open the SD card: {error}");
            Arc::new(Unavailable(error))
        }))
    }
}

/// Takes the place of an SD card that cannot be opened, so that the console still starts.
struct Unavailable(Error);

impl FileSystem for Unavailable {
    fn do_create_file(&self, _: Path<'_>, _: i64, _: CreateOption) -> Result {
        Err(self.0)
    }

    fn do_delete_file(&self, _: Path<'_>) -> Result {
        Err(self.0)
    }

    fn do_create_directory(&self, _: Path<'_>) -> Result {
        Err(self.0)
    }

    fn do_delete_directory(&self, _: Path<'_>) -> Result {
        Err(self.0)
    }

    fn do_delete_directory_recursively(&self, _: Path<'_>) -> Result {
        Err(self.0)
    }

    fn do_rename_file(&self, _: Path<'_>, _: Path<'_>) -> Result {
        Err(self.0)
    }

    fn do_rename_directory(&self, _: Path<'_>, _: Path<'_>) -> Result {
        Err(self.0)
    }

    fn do_entry_type(&self, _: Path<'_>) -> Result<DirectoryEntryType> {
        Err(self.0)
    }

    fn do_open_file(&self, _: Path<'_>, _: OpenMode) -> Result<Box<dyn File>> {
        Err(self.0)
    }

    fn do_open_directory(&self, _: Path<'_>, _: OpenDirectoryMode) -> Result<Box<dyn Directory>> {
        Err(self.0)
    }

    fn do_commit(&self) -> Result {
        Err(self.0)
    }

    fn do_clean_directory_recursively(&self, _: Path<'_>) -> Result {
        Err(self.0)
    }
}

/// The SD card for the flags and overrides of programs.
///
/// Until the card is open, it asks the service manager. The service manager waits while a query of a
/// mitm server decides, so a query must check [`is_initialized`](crate::is_initialized) first.
pub static SD_CARD: SdCard<Access> = SdCard::new(Access);

static FILE_SYSTEM: Mutex<Option<Arc<dyn FileSystem>>> = Mutex::new(None);

/// Waits for the SD card and lets the other threads use it.
#[doc(alias = "OpenGlobalSdCardFileSystem")]
pub(crate) fn open() -> Arc<dyn FileSystem> {
    let file_system = SD_CARD.wait_initialized();
    *FILE_SYSTEM.lock() = Some(file_system.clone());
    file_system
}

/// Returns the file system of the SD card, or an error if it is not open yet.
#[doc(alias = "EnsureSdInitialized")]
pub fn file_system() -> Result<Arc<dyn FileSystem>> {
    FILE_SYSTEM.lock().clone().ok_or(fs::SD_CARD_NOT_PRESENT)
}

/// Returns `/atmosphere/{path}`. The path can begin with a slash.
#[doc(alias = "FormatAtmosphereSdPath")]
pub fn atmosphere_path(path: impl Display) -> Result<PathBuf> {
    PathBuf::format(format_args!("/atmosphere/{path}"), PathFlags::empty())
}

/// Returns the path of a file that belongs to a program, `/atmosphere/contents/{program_id}/{path}`.
pub fn contents_path(program_id: ProgramId, path: impl Display) -> Result<PathBuf> {
    atmosphere_path(format_args!("contents/{program_id}/{path}"))
}

/// Returns the path of a file that replaces one in the RomFS of a program.
#[doc(alias = "FormatAtmosphereRomfsPath")]
pub fn romfs_path(program_id: ProgramId, path: impl Display) -> Result<PathBuf> {
    contents_path(program_id, format_args!("romfs/{path}"))
}

#[doc(alias("HasSdFile", "HasAtmosphereSdFile"))]
pub fn has_file(path: Path<'_>) -> bool {
    let entry_type = file_system().and_then(|file_system| file_system.entry_type(path));
    entry_type == Ok(DirectoryEntryType::FILE)
}

/// Returns whether there is an image or a folder with something in it for the RomFS of a program.
#[doc(alias = "HasSdRomfsContent")]
pub fn has_romfs_content(program_id: ProgramId) -> bool {
    has_romfs_image(program_id) == Ok(true) || has_romfs_files(program_id) == Ok(true)
}

fn has_romfs_image(program_id: ProgramId) -> Result<bool> {
    let path = contents_path(program_id, "romfs.bin")?;
    file_system()?
        .open_file(path.as_path(), OpenMode::READ)
        .map(|_| true)
}

fn has_romfs_files(program_id: ProgramId) -> Result<bool> {
    let path = contents_path(program_id, "romfs")?;
    let directory = file_system()?.open_directory(path.as_path(), OpenDirectoryMode::ALL)?;
    Ok(directory.entry_count()? > 0)
}

/// Returns whether there is a folder with pages for a program.
#[doc(alias = "HasSdManualHtmlContent")]
pub fn has_manual_html(program_id: ProgramId) -> bool {
    let path = contents_path(program_id, "manual_html");
    let directory = path.and_then(|path| {
        file_system()?.open_directory(path.as_path(), OpenDirectoryMode::DIRECTORY)
    });
    directory.is_ok()
}

/// Opens a file with exactly this size. Creates it if it is not there.
#[doc(alias = "CreateAndOpenAtmosphereSdFile")]
pub fn create_and_open(
    file_system: &dyn FileSystem,
    path: Path<'_>,
    size: i64,
) -> Result<Box<dyn File>> {
    // An error that matters comes back when the file is opened.
    let _ = file_system.create_file(path, size, CreateOption::empty());
    let file = file_system.open_file(path, OpenMode::READ_WRITE)?;
    file.set_size(size)?;
    Ok(file)
}

/// Replaces the contents of a file and returns it open, so that nobody else can change it.
#[doc(alias = "SaveAtmosphereSdFile")]
pub fn save(file_system: &dyn FileSystem, path: Path<'_>, bytes: &[u8]) -> Result<Box<dyn File>> {
    let file = create_and_open(file_system, path, bytes.len() as i64)?;
    file.write(0, bytes, WriteOption::FLUSH)?;
    Ok(file)
}
