// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

use core::fmt;

use ams_fat::{BlockDevice, Buffers, Extent, ExtentMap, OpenFlags, Volume};

use crate::config::text;
use crate::image::MAX_PARTS;
use crate::{FatalReason, FileImage, Image, PATH_SIZE, Storage};

/// The most files that an image can have.
pub const MAX_FILES: usize = FileImage::BOOT_FILES + MAX_PARTS;

/// How many pieces all files of an image together can have. This is as much
/// memory as upstream uses, but not divided evenly between the files.
#[doc(alias = "EMUMMC_FP_CLMT_COUNT")]
pub const MAX_EXTENTS: usize = MAX_FILES * 512;

/// The size of the longest path of a file of an image.
pub const FILE_PATH_SIZE: usize = PATH_SIZE + 0x20;

/// What an image in files needs. The content does not matter.
#[derive(Debug)]
pub struct ImageMemory<'a> {
    pub files: &'a mut [ExtentMap<'a>; MAX_FILES],
    /// Up to [`MAX_EXTENTS`].
    pub extents: &'a mut [Extent],
    pub path: &'a mut [u8; FILE_PATH_SIZE],
}

/// The reason why there is no image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MountError<E> {
    /// The SD card has no usable file system.
    FileSystem(ams_fat::Error<E>),
    /// A file of the image is missing or unusable.
    File(ams_fat::Error<E>),
    /// The path is not UTF-8.
    InvalidPath,
    /// The first file of the user data is empty.
    EmptyFile,
}

impl<E> MountError<E> {
    pub const fn reason(&self) -> FatalReason {
        match self {
            Self::FileSystem(_) => FatalReason::FatfsMount,
            Self::File(ams_fat::Error::TooManyExtents) => FatalReason::FatfsMemExhaustion,
            Self::File(_) | Self::InvalidPath | Self::EmptyFile => FatalReason::FatfsFileOpen,
        }
    }
}

impl<E: fmt::Display> fmt::Display for MountError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FileSystem(error) => write!(f, "cannot use the SD card: {error}"),
            Self::File(error) => write!(f, "cannot use a file of the image: {error}"),
            Self::InvalidPath => f.write_str("the path of the image is not valid"),
            Self::EmptyFile => f.write_str("the image is empty"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> core::error::Error for MountError<E> {}

impl<'a> Image<'a> {
    /// Finds the image on the SD card, which has `card_sectors` sectors.
    ///
    /// The places of the files are only looked up now. So nothing else may
    /// resize, move or delete them.
    #[doc(alias = "_file_based_emmc_initialize")]
    pub fn mount<D: BlockDevice>(
        storage: &Storage,
        card: &mut D,
        card_sectors: u32,
        buffers: &mut Buffers,
        memory: ImageMemory<'a>,
    ) -> Result<Self, MountError<D::Error>> {
        match storage {
            Storage::None => Ok(Self::None),
            Storage::Partition { start_sector } => Ok(Self::Partition {
                start_sector: *start_sector,
                card_sectors,
            }),
            Storage::Files { path } => {
                let folder =
                    core::str::from_utf8(text(path)).map_err(|_| MountError::InvalidPath)?;
                // `ref` avoids second copies of large values, which would stay
                // on the stack during all accesses.
                match Volume::mount(card, buffers) {
                    Ok(ref mut volume) => FileImage::open(volume, folder, memory).map(Self::Files),
                    Err(error) => Err(MountError::FileSystem(error)),
                }
            }
        }
    }
}

impl<'a> FileImage<'a> {
    // Inlined, the stack frames of `Volume::mount` and this would add up.
    #[inline(never)]
    fn open<D: BlockDevice>(
        volume: &mut Volume<'_, D>,
        folder: &str,
        memory: ImageMemory<'a>,
    ) -> Result<Self, MountError<D::Error>> {
        let ImageMemory {
            files,
            mut extents,
            path,
        } = memory;
        let mut start = 0;
        for part in [folder, "/eMMC/"] {
            path[start..][..part.len()].copy_from_slice(part.as_bytes());
            start += part.len();
        }

        let mut count = 0;
        for (i, file) in files.iter_mut().enumerate() {
            let number;
            let name: &[u8] = match i {
                0 => b"BOOT0",
                1 => b"BOOT1",
                _ => {
                    let part = (i - Self::BOOT_FILES) as u8;
                    number = [b'0' + part / 10, b'0' + part % 10];
                    &number
                }
            };
            let end = start + name.len();
            path[start..end].copy_from_slice(name);
            let path = core::str::from_utf8(&path[..end]).expect("every part is UTF-8");

            // A file that is protected against writing would fail later.
            let map = match volume.open_existing(path, OpenFlags::READ | OpenFlags::WRITE) {
                Ok(ref file) => volume.take_extents(file, &mut extents),
                Err(error) => Err(error),
            };
            *file = match map {
                Ok(map) => map,
                Err(ams_fat::Error::FileNotFound) if i > Self::BOOT_FILES => break,
                Err(error) => return Err(MountError::File(error)),
            };
            count += 1;
        }
        let image = Self {
            files: &files[..count],
        };
        if image.parts()[0].sector_count() == 0 {
            return Err(MountError::EmptyFile);
        }
        Ok(image)
    }
}
