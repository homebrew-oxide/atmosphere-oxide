// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

use core::fmt;

use ams_fat::{BlockDevice, Buffers, Extent, ExtentMap, OpenFlags, Volume};
use ams_util::format_to;

use crate::config::text;
use crate::image::MAX_PARTS;
use crate::{FatalReason, FileImage, Image, PATH_SIZE, Storage};

/// How many pieces all files of an image together can have. This is as much
/// memory as upstream uses, but not divided evenly between the files.
#[doc(alias = "EMUMMC_FP_CLMT_COUNT")]
pub const MAX_EXTENTS: usize = (MAX_PARTS + 2) * 512;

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
    /// The places of the files are kept in `extents`, up to [`MAX_EXTENTS`]. So
    /// nothing else may resize, move or delete them.
    #[doc(alias = "_file_based_emmc_initialize")]
    pub fn mount<D: BlockDevice>(
        storage: &Storage,
        card: &mut D,
        card_sectors: u32,
        buffers: &mut Buffers,
        extents: &'a mut [Extent],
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
                let volume = Volume::mount(card, buffers).map_err(MountError::FileSystem)?;
                FileImage::open(volume, folder, extents).map(Self::Files)
            }
        }
    }
}

impl<'a> FileImage<'a> {
    fn open<D: BlockDevice>(
        mut volume: Volume<'_, D>,
        folder: &str,
        mut extents: &'a mut [Extent],
    ) -> Result<Self, MountError<D::Error>> {
        let mut open = |name: fmt::Arguments<'_>| {
            let mut buffer = [0; PATH_SIZE + 0x20];
            let len = format_to(&mut buffer, format_args!("{folder}/eMMC/{name}"));
            // Both parts are valid UTF-8 and the buffer has space for them.
            let path = core::str::from_utf8(&buffer[..len]).expect("the path is complete");
            // A file that is protected against writing would fail later.
            let file = volume.open(path, OpenFlags::READ | OpenFlags::WRITE)?;
            volume.take_extents(&file, &mut extents)
        };

        let mut image = Self {
            boot0: open(format_args!("BOOT0")).map_err(MountError::File)?,
            boot1: open(format_args!("BOOT1")).map_err(MountError::File)?,
            parts: [ExtentMap::EMPTY; MAX_PARTS],
            part_count: 0,
        };
        for (i, part) in image.parts.iter_mut().enumerate() {
            *part = match open(format_args!("{i:02}")) {
                Ok(part) => part,
                Err(ams_fat::Error::FileNotFound) if i != 0 => break,
                Err(error) => return Err(MountError::File(error)),
            };
            image.part_count += 1;
        }
        if image.parts[0].sector_count() == 0 {
            return Err(MountError::EmptyFile);
        }
        Ok(image)
    }
}
