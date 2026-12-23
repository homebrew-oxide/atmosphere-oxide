// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;

use ams_crypto::Digest;
use ams_fs::{DirectoryEntryType, File, FileSystem, OpenMode, Path, ReadOption};
use ams_ncm_types::SystemDataId;
use ams_results::{Result, fs, updater};

use crate::{BootImageUpdateType, Platform, Sha256};

/// The places of an image in a package. The first one that is there counts.
type Candidates = [Path<'static>];

/// The paths of the images for a kind of console.
struct Paths {
    bct: &'static Candidates,
    package1: &'static Candidates,
    package2: &'static Candidates,
}

const ERISTA: Paths = Paths {
    bct: &[Path::from_static("/nx/bct")],
    package1: &[Path::from_static("/nx/package1")],
    package2: &[Path::from_static("/nx/package2")],
};

const MARIKO: Paths = Paths {
    bct: &[Path::from_static("/a/bct"), Path::from_static("/nx/bct")],
    package1: &[
        Path::from_static("/a/package1"),
        Path::from_static("/nx/package1"),
    ],
    package2: &[
        Path::from_static("/a/package2"),
        Path::from_static("/nx/package2"),
    ],
};

/// A boot image package that is open.
pub(crate) struct Package {
    file_system: Box<dyn FileSystem>,
    paths: &'static Paths,
}

impl Package {
    pub(crate) fn open(
        platform: &impl Platform,
        id: SystemDataId,
        update_type: BootImageUpdateType,
    ) -> Result<Self> {
        let file_system = platform.open_system_data(id).map_err(|error| match error {
            fs::TARGET_NOT_FOUND => updater::BOOT_IMAGE_PACKAGE_NOT_FOUND,
            _ => error,
        })?;
        Ok(Self {
            file_system,
            paths: match update_type {
                BootImageUpdateType::Erista => &ERISTA,
                BootImageUpdateType::Mariko => &MARIKO,
            },
        })
    }

    pub(crate) fn bct(&self) -> Result<Image> {
        self.image(self.paths.bct)
    }

    pub(crate) fn package1(&self) -> Result<Image> {
        self.image(self.paths.package1)
    }

    pub(crate) fn package2(&self) -> Result<Image> {
        self.image(self.paths.package2)
    }

    #[doc(alias = "ChooseCandidatePath")]
    fn image(&self, candidates: &Candidates) -> Result<Image> {
        let is_file =
            |path: &&Path<'_>| self.file_system.entry_type(**path) == Ok(DirectoryEntryType::FILE);
        let path = candidates.iter().find(is_file).or(candidates.last());
        let path = *path.expect("every image has a path");
        match self.file_system.open_file(path, OpenMode::READ) {
            Ok(file) => Ok(Image { file, offset: 0 }),
            Err(fs::PATH_NOT_FOUND) => Err(updater::INVALID_BOOT_IMAGE_PACKAGE),
            Err(error) => Err(error),
        }
    }
}

/// An image in a package, which is read from the start to the end.
pub(crate) struct Image {
    file: Box<dyn File>,
    offset: i64,
}

impl Image {
    /// Reads the next bytes. Their number is less than the size of the buffer at the end.
    #[doc(alias = "ReadFile")]
    pub(crate) fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let size = self.file.read(self.offset, buffer, ReadOption::empty())?;
        self.offset += size as i64;
        Ok(size)
    }

    /// Returns the size and the hash of the whole image.
    #[doc(alias = "GetFileHash")]
    pub(crate) fn hash(mut self, work: &mut [u8]) -> Result<(usize, [u8; 32])> {
        let mut hash = Sha256::new();
        loop {
            let size = self.read(work)?;
            hash.update(&work[..size]);
            if size < work.len() {
                return Ok((self.offset as usize, hash.finish()));
            }
        }
    }
}
