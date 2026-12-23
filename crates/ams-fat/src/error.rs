// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

pub type Result<T, E> = core::result::Result<T, Error<E>>;

/// The reason why an operation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "FRESULT")]
pub enum Error<E> {
    #[doc(alias = "FR_DISK_ERR")]
    #[doc(alias = "FR_NOT_READY")]
    Device(E),
    /// There is no file system that this crate supports.
    #[doc(alias = "FR_NO_FILESYSTEM")]
    NoFileSystem,
    /// The file system contradicts itself.
    #[doc(alias = "FR_INT_ERR")]
    Corrupted,
    /// The last part of the path does not exist.
    #[doc(alias = "FR_NO_FILE")]
    FileNotFound,
    /// A directory in the path does not exist.
    #[doc(alias = "FR_NO_PATH")]
    PathNotFound,
    #[doc(alias = "FR_INVALID_NAME")]
    InvalidName,
    #[doc(alias = "FR_EXIST")]
    AlreadyExists,
    /// The file is read-only or was opened without this kind of access.
    #[doc(alias = "FR_DENIED")]
    AccessDenied,
    IsDirectory,
    NotDirectory,
    DirectoryNotEmpty,
    /// The directory has the largest possible size.
    DirectoryFull,
    /// There is not enough space, or not enough in one piece.
    NoSpace,
    /// The file would get larger than the file system allows.
    FileTooLarge,
    /// The file has more extents than the caller made room for.
    #[doc(alias = "FR_NOT_ENOUGH_CORE")]
    TooManyExtents,
}

impl<E> From<E> for Error<E> {
    fn from(error: E) -> Self {
        Self::Device(error)
    }
}

impl<E: fmt::Display> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Device(error) => return write!(f, "device error: {error}"),
            Self::NoFileSystem => "no supported file system",
            Self::Corrupted => "the file system is damaged",
            Self::FileNotFound => "no such file or directory",
            Self::PathNotFound => "no such directory in the path",
            Self::InvalidName => "invalid name",
            Self::AlreadyExists => "the name already exists",
            Self::AccessDenied => "access denied",
            Self::IsDirectory => "this is a directory",
            Self::NotDirectory => "this is not a directory",
            Self::DirectoryNotEmpty => "the directory is not empty",
            Self::DirectoryFull => "the directory is full",
            Self::NoSpace => "not enough free space",
            Self::FileTooLarge => "the file is too large",
            Self::TooManyExtents => "the file has too many fragments",
        })
    }
}

impl<E: fmt::Debug + fmt::Display> core::error::Error for Error<E> {}
