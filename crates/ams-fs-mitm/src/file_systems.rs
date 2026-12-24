// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What clients get in the place of a file system.

use alloc::boxed::Box;
use alloc::sync::Arc;

use ams_fs::{
    CreateOption, Directory, DirectoryEntryType, File, FileSystem, FileTimeStamp,
    INVALID_SYSTEM_SAVE_DATA_ID, OpenDirectoryMode, OpenMode, Path, PathBuf, ReadOnlyFileSystem,
    SaveDataAttribute, SaveDataSpaceId, SaveDataType, UserId, ensure_directory,
};
use ams_fssystem_fs::{
    DirectorySaveDataFileSystem, SaveDataOptions, SubDirectoryFileSystem,
    copy_directory_recursively,
};
use ams_ncm_types::ProgramId;
use ams_results::{Result, fs};

/// Two file systems for reading. What the first one does not have comes from the second one.
///
/// The content of directories is not combined.
#[derive(Debug)]
#[doc(alias = "ReadOnlyLayeredFileSystem")]
pub(crate) struct LayeredFileSystem<A, B>(ReadOnlyFileSystem<A>, ReadOnlyFileSystem<B>);

impl<A, B> LayeredFileSystem<A, B> {
    pub fn new(first: A, second: B) -> Self {
        Self(ReadOnlyFileSystem(first), ReadOnlyFileSystem(second))
    }
}

impl<A: FileSystem, B: FileSystem> FileSystem for LayeredFileSystem<A, B> {
    fn do_create_file(&self, _: Path<'_>, _: i64, _: CreateOption) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_delete_file(&self, _: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_create_directory(&self, _: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_delete_directory(&self, _: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_delete_directory_recursively(&self, _: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_rename_file(&self, _: Path<'_>, _: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_rename_directory(&self, _: Path<'_>, _: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        self.0.entry_type(path).or_else(|_| self.1.entry_type(path))
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        let first = self.0.open_file(path, mode);
        first.or_else(|_| self.1.open_file(path, mode))
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        let first = self.0.open_directory(path, mode);
        first.or_else(|_| self.1.open_directory(path, mode))
    }

    fn do_commit(&self) -> Result {
        Ok(())
    }

    fn do_free_space_size(&self, _: Path<'_>) -> Result<i64> {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_total_space_size(&self, _: Path<'_>) -> Result<i64> {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_clean_directory_recursively(&self, _: Path<'_>) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn do_file_time_stamp(&self, path: Path<'_>) -> Result<FileTimeStamp> {
        let first = self.0.file_time_stamp(path);
        first.or_else(|_| self.1.file_time_stamp(path))
    }
}

/// Returns where the save data of a program are on the SD card. An emulated eMMC has its own.
#[doc(alias("GetDirectorySaveDataPath", "SaveUtil"))]
fn save_data_path(
    program_id: ProgramId,
    space_id: SaveDataSpaceId,
    attribute: &SaveDataAttribute,
    is_emummc: bool,
) -> Result<PathBuf> {
    let emummc = if is_emummc { "emummc" } else { "sysmmc" };
    let space = match space_id {
        SaveDataSpaceId::SYSTEM | SaveDataSpaceId::PROPER_SYSTEM => "sys",
        SaveDataSpaceId::USER => "user",
        SaveDataSpaceId::SD_SYSTEM => "sd_sys",
        SaveDataSpaceId::TEMPORARY => "temp",
        SaveDataSpaceId::SD_USER => "sd_user",
        SaveDataSpaceId::SAFE_MODE => "safe",
        _ => return Err(fs::INVALID_SAVE_DATA_SPACE_ID),
    };
    let kind = match attribute.save_data_type {
        SaveDataType::SYSTEM => "system",
        SaveDataType::ACCOUNT => "account",
        SaveDataType::BCAT => "bcat",
        SaveDataType::DEVICE => "device",
        SaveDataType::TEMPORARY => "temp",
        SaveDataType::CACHE => "cache",
        SaveDataType::SYSTEM_BCAT => "system_bcat",
        _ => return Err(fs::INVALID_ARGUMENT.into()),
    };

    let (id, user) = (attribute.system_save_data_id, attribute.user_id);
    if id != INVALID_SYSTEM_SAVE_DATA_ID && user == UserId::INVALID {
        PathBuf::fixed(format_args!(
            "/atmosphere/saves/{emummc}/{space}/{kind}/{id:016x}"
        ))
    } else {
        PathBuf::fixed(format_args!(
            "/atmosphere/saves/{emummc}/{space}/{kind}/{program_id}/{:016x}{:016x}",
            user.0[1], user.0[0]
        ))
    }
}

/// Opens save data on the SD card. The first time they are a copy of `original`.
pub(crate) fn open_save_data(
    sd_card: Arc<dyn FileSystem>,
    original: &dyn FileSystem,
    program_id: ProgramId,
    space_id: SaveDataSpaceId,
    attribute: &SaveDataAttribute,
    is_emummc: bool,
) -> Result<impl FileSystem + use<>> {
    let path = save_data_path(program_id, space_id, attribute, is_emummc)?;
    let is_new = sd_card.entry_type(path.as_path()).err() == Some(fs::PATH_NOT_FOUND);
    ensure_directory(&*sd_card, path.as_path())?;

    let save_data = DirectorySaveDataFileSystem::new(
        SubDirectoryFileSystem::new(sd_card, path.as_path())?,
        SaveDataOptions {
            is_journaling_supported: true,
            is_multi_commit_supported: true,
            is_journaling_enabled: true,
        },
    )?;
    if is_new {
        let mut buffer = [0; 0x800];
        // Like upstream, the game starts with what could be copied.
        let _ =
            copy_directory_recursively(&save_data, original, Path::ROOT, Path::ROOT, &mut buffer);
    }
    Ok(save_data)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: ProgramId = ProgramId(0x0100_0000_0001_2000);

    fn path(
        space_id: SaveDataSpaceId,
        kind: SaveDataType,
        id: u64,
        user: UserId,
    ) -> Result<PathBuf> {
        let attribute = SaveDataAttribute::new(PROGRAM, kind, user, id);
        save_data_path(PROGRAM, space_id, &attribute, id == 0)
    }

    #[test]
    fn save_data_have_their_own_folder() {
        let user = UserId([0xAB, 0x1234_5678_9ABC_DEF0]);
        let account = path(SaveDataSpaceId::USER, SaveDataType::ACCOUNT, 0, user);
        assert_eq!(
            account.unwrap().as_path().as_bytes(),
            b"/atmosphere/saves/emummc/user/account/0100000000012000/123456789abcdef000000000000000ab"
        );
        // Only save data of the system without a user go by their ID.
        let id = 0x8000_0000_0000_0010;
        let system = path(
            SaveDataSpaceId::SYSTEM,
            SaveDataType::SYSTEM,
            id,
            UserId::INVALID,
        );
        assert_eq!(
            system.unwrap().as_path().as_bytes(),
            b"/atmosphere/saves/sysmmc/sys/system/8000000000000010"
        );
        let system = path(
            SaveDataSpaceId::SD_SYSTEM,
            SaveDataType::SYSTEM_BCAT,
            id,
            user,
        );
        assert_eq!(
            system.unwrap().as_path().as_bytes(),
            b"/atmosphere/saves/sysmmc/sd_sys/system_bcat/0100000000012000/123456789abcdef000000000000000ab"
        );

        let unknown = path(SaveDataSpaceId(9), SaveDataType::ACCOUNT, 0, user);
        assert_eq!(unknown.err(), Some(fs::INVALID_SAVE_DATA_SPACE_ID));
        let unknown = path(SaveDataSpaceId::USER, SaveDataType(9), 0, user);
        assert_eq!(unknown.err(), Some(fs::INVALID_ARGUMENT.into()));
    }
}
