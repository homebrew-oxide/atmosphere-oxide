// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The code of programs, which files on the SD card can replace.

use alloc::boxed::Box;
use alloc::sync::Arc;

use ams_fs::{
    CodeVerificationData, ContentAttributes, CreateOption, Directory, DirectoryEntryType, File,
    FileStorage, FileSystem, OpenDirectoryMode, OpenMode, Path, PathBuf, PathFlags,
    ReadOnlyFileSystem, RomFsFileSystem, has_file, try_arc, try_box,
};
use ams_fs_client::{
    RemoteFileSystem, SD_CARD_FILE_SYSTEM_MOUNT_NAME, ServiceObject, mount_code_with,
    mount_sd_card, open_code_file_system, open_file, open_package, open_sd_card,
};
use ams_fssystem_fs::{
    PartitionFileSystem, PartitionFormat, SubDirectoryFileSystem, external_code,
};
use ams_ncm_types::{ProgramId, StorageId};
use ams_os::{Mutex, expect_success};
use ams_results::{Result, fs};
use bytemuck::Zeroable;

type CodeFileSystem = Box<dyn FileSystem>;

/// The program whose code is wanted.
#[derive(Clone, Copy, Debug)]
pub struct ProgramCode<'a> {
    /// The path of the installed content, which services understand.
    pub path: &'a [u8],
    pub attributes: ContentAttributes,
    pub program_id: ProgramId,
    /// Since 20.0.0 the service finds the program with this instead of the path.
    pub storage_id: StorageId,
    /// Whether the SD card can be used already. If not, only the installed code counts.
    #[doc(alias = "IsSdCardInitialized")]
    pub is_sd_card_initialized: bool,
}

/// `/atmosphere/stratosphere.romfs` with the programs of Atmosphère.
#[doc(alias = "g_stratosphere_romfs_fs")]
static STRATOSPHERE_ROM_FS: Mutex<Option<Arc<RomFsFileSystem>>> = Mutex::new(None);

/// Ends the program if the file is missing or damaged, because Atmosphère does not work without.
#[doc(alias("EnsureStratosphereRomfsMounted", "GetStratosphereRomFsFileSystem"))]
fn stratosphere_rom_fs() -> Arc<RomFsFileSystem> {
    fn open() -> Result<Arc<RomFsFileSystem>> {
        mount_sd_card("#strat-romfs-sd")?;
        let file = open_file(
            "#strat-romfs-sd:/atmosphere/stratosphere.romfs",
            OpenMode::READ,
        )?;
        let error = fs::ALLOCATION_MEMORY_FAILED_NEW;
        let image = try_arc(FileStorage::new(file), error)?;
        try_arc(RomFsFileSystem::new(image)?, error)
    }

    let mut rom_fs = STRATOSPHERE_ROM_FS.lock();
    rom_fs.get_or_insert_with(|| expect_success(open())).clone()
}

fn boxed(file_system: impl FileSystem + 'static) -> Result<CodeFileSystem> {
    Ok(try_box(
        file_system,
        fs::ALLOCATION_MEMORY_FAILED_IN_CODE_A,
    )?)
}

/// Opens a package on the SD card. The path starts with a slash.
fn open_package_on_sd_card(path: &[u8]) -> Result<RemoteFileSystem<ServiceObject>> {
    open_package([SD_CARD_FILE_SYSTEM_MOUNT_NAME.as_bytes(), b":", path].concat())
}

#[doc(alias = "OpenStratosphereCodeFileSystem")]
fn open_stratosphere_package(path: Path<'_>) -> Result<PartitionFileSystem> {
    let package = FileStorage::open(&*stratosphere_rom_fs(), path, OpenMode::READ)?;
    let package = try_arc(package, fs::ALLOCATION_MEMORY_FAILED_IN_CODE_A)?;
    PartitionFileSystem::new(package, PartitionFormat::Plain)
}

/// Opens the package of the user, the one of Atmosphère or the installed code, whichever is there
/// first. Only the installed code has data to verify.
#[doc(alias = "OpenSdCardCodeOrStratosphereCodeOrCodeFileSystem")]
fn open_code(program: &ProgramCode<'_>) -> Result<(CodeFileSystem, CodeVerificationData)> {
    let ProgramCode {
        path,
        attributes,
        program_id,
        storage_id,
        is_sd_card_initialized,
    } = *program;
    if is_sd_card_initialized {
        let package = PathBuf::fixed(format_args!("/atmosphere/contents/{program_id}/exefs.nsp"))?;
        let package = package.as_path();
        let file_system = open_package_on_sd_card(package.as_bytes())
            .and_then(boxed)
            .or_else(|_| open_stratosphere_package(package).and_then(boxed));
        if let Ok(file_system) = file_system {
            return Ok((file_system, CodeVerificationData::zeroed()));
        }
    }
    let (file_system, data) = open_code_file_system(path, attributes, program_id, storage_id)?;
    Ok((boxed(file_system)?, data))
}

/// Finds the files of a program. Files can only be opened, and only to read them.
#[doc(alias("AtmosphereCodeFileSystem", "OpenFileOnlyFileSystem"))]
#[doc(alias = "SdCardRedirectionCodeFileSystem")]
struct RedirectedCode {
    /// The program whose code another process can replace at any time.
    external_id: Option<ProgramId>,
    /// The package of the homebrew loader, if it takes the place of the program.
    hbl: Option<ReadOnlyFileSystem<RemoteFileSystem<ServiceObject>>>,
    /// The directory of the program on the SD card.
    sd_card: Option<ReadOnlyFileSystem<SubDirectoryFileSystem<RemoteFileSystem<ServiceObject>>>>,
    /// Whether files on the SD card replace files of the code. They can hide files anyway.
    is_redirected: bool,
    code: ReadOnlyFileSystem<CodeFileSystem>,
}

impl RedirectedCode {
    /// Wraps the code. Goes on without the directory on the SD card if it cannot be opened.
    fn new(program: &ProgramCode<'_>, code: CodeFileSystem) -> Self {
        let open_directory = || {
            let id = program.program_id;
            let directory = PathBuf::fixed(format_args!("/atmosphere/contents/{id}/exefs"))?;
            SubDirectoryFileSystem::new(open_sd_card()?, directory.as_path())
        };
        let sd_card = match program.is_sd_card_initialized {
            true => open_directory().ok(),
            false => None,
        };
        Self {
            external_id: None,
            hbl: None,
            sd_card: sd_card.map(ReadOnlyFileSystem),
            is_redirected: false,
            code: ReadOnlyFileSystem(code),
        }
    }

    /// Returns whether an empty file on the SD card says that the program has no such file.
    #[doc(alias = "IsFileStubbed")]
    fn is_stubbed(&self, path: Path<'_>) -> bool {
        let Some(sd_card) = &self.sd_card else {
            return false;
        };
        PathBuf::new(&[path.as_bytes(), b".stub"].concat(), PathFlags::empty())
            .and_then(|path| has_file(sd_card, path.as_path()))
            .unwrap_or(false)
    }
}

impl FileSystem for RedirectedCode {
    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        if mode != OpenMode::READ {
            return Err(fs::INVALID_OPEN_MODE);
        }
        if let Some(program_id) = self.external_id
            && let Some(file_system) = external_code::file_system(program_id)?
        {
            return file_system.open_file(path, mode);
        }
        if let Some(hbl) = &self.hbl {
            return hbl.open_file(path, mode);
        }
        if self.is_redirected
            && let Some(sd_card) = &self.sd_card
            && let Ok(file) = sd_card.open_file(path, mode)
        {
            return Ok(file);
        }
        if self.is_stubbed(path) {
            return Err(fs::PATH_NOT_FOUND);
        }
        self.code.open_file(path, mode)
    }

    fn do_commit(&self) -> Result {
        Ok(())
    }

    fn do_create_file(&self, _path: Path<'_>, _size: i64, _option: CreateOption) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_delete_file(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_create_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_delete_directory(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_delete_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_clean_directory_recursively(&self, _path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_rename_file(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_rename_directory(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_entry_type(&self, _path: Path<'_>) -> Result<DirectoryEntryType> {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_open_directory(
        &self,
        _path: Path<'_>,
        _mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_free_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_total_space_size(&self, _path: Path<'_>) -> Result<i64> {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_commit_provisionally(&self, _counter: i64) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }
}

/// Opens the code of a program: `exefs.nsp` of the user, the one of Atmosphère or what is
/// installed. A file with the ending `.stub` in the `exefs` directory of the user hides a file.
///
/// The verification data are zero unless the installed code is used.
pub fn open_code_for_atmosphere(
    program: &ProgramCode<'_>,
) -> Result<(Box<dyn FileSystem>, CodeVerificationData)> {
    let (code, data) = open_code(program)?;
    Ok((boxed(RedirectedCode::new(program, code))?, data))
}

/// Opens the code of a program like [`open_code_for_atmosphere`], with more ways to replace it.
///
/// - What another process gives to [`external_code`] comes before everything else.
/// - `hbl_path` is the package of the homebrew loader on the SD card, if it takes the place of
///   the program.
/// - With `is_specific`, files in the `exefs` directory of the user replace single files.
pub fn open_code_for_atmosphere_with_redirection(
    program: &ProgramCode<'_>,
    hbl_path: Option<&[u8]>,
    is_specific: bool,
) -> Result<(Box<dyn FileSystem>, CodeVerificationData)> {
    let open_hbl = |path: &[u8]| {
        let path = path.strip_prefix(b"/").unwrap_or(path);
        open_package_on_sd_card(&[b"/", path].concat())
    };
    let hbl = hbl_path.map(open_hbl).transpose()?;
    let (code, data) = open_code(program)?;
    let code = RedirectedCode {
        external_id: Some(program.program_id),
        hbl: hbl.map(ReadOnlyFileSystem),
        is_redirected: is_specific,
        ..RedirectedCode::new(program, code)
    };
    Ok((boxed(code)?, data))
}

/// Mounts the file system of [`open_code_for_atmosphere`].
pub fn mount_code_for_atmosphere(
    name: &str,
    program: &ProgramCode<'_>,
) -> Result<CodeVerificationData> {
    let ProgramCode {
        path, program_id, ..
    } = *program;
    mount_code_with("MountCodeForAtmosphere", name, path, program_id, || {
        open_code_for_atmosphere(program)
    })
}

/// Mounts the file system of [`open_code_for_atmosphere_with_redirection`].
pub fn mount_code_for_atmosphere_with_redirection(
    name: &str,
    program: &ProgramCode<'_>,
    hbl_path: Option<&[u8]>,
    is_specific: bool,
) -> Result<CodeVerificationData> {
    const FUNCTION: &str = "MountCodeForAtmosphereWithRedirection";
    mount_code_with(FUNCTION, name, program.path, program.program_id, || {
        open_code_for_atmosphere_with_redirection(program, hbl_path, is_specific)
    })
}
