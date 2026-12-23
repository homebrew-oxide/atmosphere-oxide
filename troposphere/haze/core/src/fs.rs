// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the responder needs from the storage.

use alloc::vec::Vec;

use crate::Result;

/// The most entries that one [`read_directory`](FileSystem::read_directory) returns.
pub const DIRECTORY_READ_SIZE: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryType {
    Directory,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenMode {
    Read,
    /// Writes inside the size of the file.
    Write,
    /// Writes that may also grow the file.
    Append,
}

/// A file system like the one of the `fsp-srv` service. Paths are absolute and may repeat the
/// slash. Files and directories close when they are dropped.
///
/// Failures of the file system itself are [`Error::Fs`](crate::Error::Fs). After the program was
/// asked to stop, every call returns [`Error::Stop`](crate::Error::Stop).
pub trait FileSystem {
    type File;
    type Directory;

    fn total_space(&mut self, path: &[u8]) -> Result<i64>;
    fn free_space(&mut self, path: &[u8]) -> Result<i64>;
    fn entry_type(&mut self, path: &[u8]) -> Result<EntryType>;
    fn create_file(&mut self, path: &[u8]) -> Result<()>;
    fn delete_file(&mut self, path: &[u8]) -> Result<()>;
    fn rename_file(&mut self, from: &[u8], to: &[u8]) -> Result<()>;
    fn create_directory(&mut self, path: &[u8]) -> Result<()>;
    fn delete_directory_recursively(&mut self, path: &[u8]) -> Result<()>;
    fn rename_directory(&mut self, from: &[u8], to: &[u8]) -> Result<()>;

    fn open_file(&mut self, path: &[u8], mode: OpenMode) -> Result<Self::File>;
    fn file_size(&mut self, file: &mut Self::File) -> Result<i64>;
    fn set_file_size(&mut self, file: &mut Self::File, size: i64) -> Result<()>;
    /// Returns how many bytes were read, which is less than asked for only at the end.
    fn read_file(&mut self, file: &mut Self::File, offset: i64, data: &mut [u8]) -> Result<usize>;
    fn write_file(&mut self, file: &mut Self::File, offset: i64, data: &[u8]) -> Result<()>;

    fn open_directory(&mut self, path: &[u8]) -> Result<Self::Directory>;
    fn entry_count(&mut self, directory: &mut Self::Directory) -> Result<i64>;
    /// Appends the next names, each followed by a zero, and returns how many.
    fn read_directory(
        &mut self,
        directory: &mut Self::Directory,
        names: &mut Vec<u8>,
    ) -> Result<usize>;
}
