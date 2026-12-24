// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::{
    CreateOption, DirectoryEntryType, FileTimeStamp, OpenDirectoryMode, OpenMode, OperationId,
    QueryId, QueryRangeInfo, ReadOption, WriteOption,
};
use ams_sf::{
    InNonSecureBuffer, InStruct, ObjectWithId, OutBuffer, OutNonSecureBuffer, Result, interface,
};

use crate::Path;

interface! {
    /// An open file.
    pub trait IFile(0xF371_6DA1) => FileClient {
        /// Returns the number of bytes that were read.
        [0] fn read(
            &self,
            offset: i64,
            buffer: OutNonSecureBuffer<'_>,
            size: i64,
            option: ReadOption,
        ) -> Result<i64>;
        [1] fn write(
            &self,
            offset: i64,
            buffer: InNonSecureBuffer<'_>,
            size: i64,
            option: WriteOption,
        ) -> Result;
        [2] fn flush(&self) -> Result;
        [3] fn set_size(&self, size: i64) -> Result;
        #[doc(alias = "GetSize")]
        [4] fn size(&self) -> Result<i64>;
        /// The result only has a meaning for [`OperationId::QUERY_RANGE`].
        [5, V4_0_0..] fn operate_range(&self, operation: OperationId, offset: i64, size: i64)
            -> Result<QueryRangeInfo>;
        [6, V12_0_0..] fn operate_range_with_buffer(
            &self,
            output: OutNonSecureBuffer<'_>,
            input: InNonSecureBuffer<'_>,
            operation: OperationId,
            offset: i64,
            size: i64,
        ) -> Result;
    }
}

interface! {
    /// An open directory.
    pub trait IDirectory(0xB495_3DB6) => DirectoryClient {
        /// Writes the next [`DirectoryEntry`](ams_fs::DirectoryEntry)s and returns their number.
        [0] fn read(&self, entries: OutBuffer<'_>) -> Result<i64>;
        #[doc(alias = "GetEntryCount")]
        [1] fn entry_count(&self) -> Result<i64>;
    }
}

interface! {
    /// Files and directories.
    pub trait IFileSystem(0xD4EA_59E7) => FileSystemClient {
        [0] fn create_file(&self, path: InStruct<'_, Path>, size: i64, option: CreateOption)
            -> Result;
        [1] fn delete_file(&self, path: InStruct<'_, Path>) -> Result;
        [2] fn create_directory(&self, path: InStruct<'_, Path>) -> Result;
        [3] fn delete_directory(&self, path: InStruct<'_, Path>) -> Result;
        [4] fn delete_directory_recursively(&self, path: InStruct<'_, Path>) -> Result;
        [5] fn rename_file(&self, old_path: InStruct<'_, Path>, new_path: InStruct<'_, Path>)
            -> Result;
        [6] fn rename_directory(&self, old_path: InStruct<'_, Path>, new_path: InStruct<'_, Path>)
            -> Result;
        #[doc(alias = "GetEntryType")]
        [7] fn entry_type(&self, path: InStruct<'_, Path>) -> Result<DirectoryEntryType>;
        [8] fn open_file(&self, path: InStruct<'_, Path>, mode: OpenMode)
            -> Result<ObjectWithId<dyn IFile>>;
        [9] fn open_directory(&self, path: InStruct<'_, Path>, mode: OpenDirectoryMode)
            -> Result<ObjectWithId<dyn IDirectory>>;
        [10] fn commit(&self) -> Result;
        #[doc(alias = "GetFreeSpaceSize")]
        [11] fn free_space_size(&self, path: InStruct<'_, Path>) -> Result<i64>;
        #[doc(alias = "GetTotalSpaceSize")]
        [12] fn total_space_size(&self, path: InStruct<'_, Path>) -> Result<i64>;
        [13, V3_0_0..] fn clean_directory_recursively(&self, path: InStruct<'_, Path>) -> Result;
        #[doc(alias = "GetFileTimeStampRaw")]
        [14, V3_0_0..] fn file_time_stamp(&self, path: InStruct<'_, Path>) -> Result<FileTimeStamp>;
        [15, V4_0_0..] fn query_entry(
            &self,
            output: OutNonSecureBuffer<'_>,
            input: InNonSecureBuffer<'_>,
            query: QueryId,
            path: InStruct<'_, Path>,
        ) -> Result;
    }
}
