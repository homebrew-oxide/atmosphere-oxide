// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::{DirectoryEntry, OpenDirectoryMode, OpenMode, ReadOption, WriteOption};
use ams_sf::{
    InNonSecureBuffer, InStruct, Object, OutArray, OutBuffer, OutNonSecureBuffer, Result, interface,
};

/// A path in a message. Zeros fill the rest.
pub type Path = ams_fssrv_sf::Path;

interface! {
    /// An open file of the computer.
    pub trait IFileAccessor(0x985A_04E3) => FileAccessorClient {
        /// Returns the number of bytes that were read.
        [0] fn read_file(&self, offset: i64, buffer: OutNonSecureBuffer<'_>, option: ReadOption)
            -> Result<i64>;
        [1] fn write_file(&self, offset: i64, buffer: InNonSecureBuffer<'_>, option: WriteOption)
            -> Result;
        [2] fn get_file_size(&self) -> Result<i64>;
        [3] fn set_file_size(&self, size: i64) -> Result;
        [4] fn flush_file(&self) -> Result;
        [5] fn set_priority_for_file(&self, priority: i32) -> Result;
        [6] fn get_priority_for_file(&self) -> Result<i32>;
    }
}

interface! {
    /// An open directory of the computer.
    pub trait IDirectoryAccessor(0x070B_ADB5) => DirectoryAccessorClient {
        [0] fn get_entry_count(&self) -> Result<i64>;
        /// Returns the number of entries that were read.
        [1] fn read(&self, out_entries: OutArray<'_, DirectoryEntry>) -> Result<i64>;
        [2] fn set_priority_for_directory(&self, priority: i32) -> Result;
        [3] fn get_priority_for_directory(&self) -> Result<i32>;
    }
}

interface! {
    /// Files and directories of the computer.
    pub trait IFileManager(0xA15A_F3E1) => FileManagerClient {
        [0] fn open_file(&self, path: InStruct<'_, Path>, open_mode: OpenMode, case_sensitive: bool)
            -> Result<Object<dyn IFileAccessor>>;
        [1] fn file_exists(&self, path: InStruct<'_, Path>, case_sensitive: bool) -> Result<bool>;
        [2] fn delete_file(&self, path: InStruct<'_, Path>, case_sensitive: bool) -> Result;
        [3] fn rename_file(
            &self,
            old_path: InStruct<'_, Path>,
            new_path: InStruct<'_, Path>,
            case_sensitive: bool,
        ) -> Result;
        #[doc(alias = "GetIOType")]
        [4] fn get_io_type(&self, path: InStruct<'_, Path>, case_sensitive: bool) -> Result<i32>;
        [5] fn open_directory(
            &self,
            path: InStruct<'_, Path>,
            open_mode: OpenDirectoryMode,
            case_sensitive: bool,
        ) -> Result<Object<dyn IDirectoryAccessor>>;
        [6] fn directory_exists(&self, path: InStruct<'_, Path>, case_sensitive: bool)
            -> Result<bool>;
        [7] fn create_directory(&self, path: InStruct<'_, Path>, case_sensitive: bool) -> Result;
        [8] fn delete_directory(
            &self,
            path: InStruct<'_, Path>,
            recursively: bool,
            case_sensitive: bool,
        ) -> Result;
        [9] fn rename_directory(
            &self,
            old_path: InStruct<'_, Path>,
            new_path: InStruct<'_, Path>,
            case_sensitive: bool,
        ) -> Result;
        [10] fn create_file(&self, path: InStruct<'_, Path>, size: i64, case_sensitive: bool)
            -> Result;
        /// Returns when the file was created, read and changed.
        [11] fn get_file_time_stamp(&self, path: InStruct<'_, Path>, case_sensitive: bool)
            -> Result<(u64, u64, u64)>;
        [12] fn get_case_sensitive_path(&self, path: InStruct<'_, Path>, out: OutBuffer<'_>)
            -> Result;
        /// Returns the free space for the user, all space and all free space.
        #[doc(alias = "GetDiskFreeSpaceExW")]
        [13] fn get_disk_free_space(&self, path: InStruct<'_, Path>) -> Result<(i64, i64, i64)>;
    }
}

interface! {
    /// Like [`IFileManager`], for systems before 6.0.0. It does not care about the case.
    pub trait IDeprecatedFileManager(0xA15A_F3E1) => DeprecatedFileManagerClient {
        [0] fn open_file(&self, path: InStruct<'_, Path>, open_mode: OpenMode)
            -> Result<Object<dyn IFileAccessor>>;
        [1] fn file_exists(&self, path: InStruct<'_, Path>) -> Result<bool>;
        [2] fn delete_file(&self, path: InStruct<'_, Path>) -> Result;
        [3] fn rename_file(&self, old_path: InStruct<'_, Path>, new_path: InStruct<'_, Path>)
            -> Result;
        #[doc(alias = "GetIOType")]
        [4] fn get_io_type(&self, path: InStruct<'_, Path>) -> Result<i32>;
        [5] fn open_directory(&self, path: InStruct<'_, Path>, open_mode: OpenDirectoryMode)
            -> Result<Object<dyn IDirectoryAccessor>>;
        [6] fn directory_exists(&self, path: InStruct<'_, Path>) -> Result<bool>;
        [7] fn create_directory(&self, path: InStruct<'_, Path>) -> Result;
        [8] fn delete_directory(&self, path: InStruct<'_, Path>, recursively: bool) -> Result;
        [9] fn rename_directory(&self, old_path: InStruct<'_, Path>, new_path: InStruct<'_, Path>)
            -> Result;
        [10] fn create_file(&self, path: InStruct<'_, Path>, size: i64) -> Result;
        /// Returns when the file was created, read and changed.
        [11] fn get_file_time_stamp(&self, path: InStruct<'_, Path>) -> Result<(u64, u64, u64)>;
        [12] fn get_case_sensitive_path(&self, path: InStruct<'_, Path>, out: OutBuffer<'_>)
            -> Result;
        /// Returns the free space for the user, all space and all free space.
        #[doc(alias = "GetDiskFreeSpaceExW")]
        [13] fn get_disk_free_space(&self, path: InStruct<'_, Path>) -> Result<(i64, i64, i64)>;
    }
}
