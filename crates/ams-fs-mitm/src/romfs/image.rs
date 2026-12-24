// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::rom::RomFileSystemInformation;
use ams_fs::{File, FileSystem, OpenMode, Path, PathBuf, Storage};
use ams_results::{Result, fs};

use super::builder::{Builder, Image};
use super::records::{Name, Names};
use crate::heap::BuildHeap;

/// The index of the root directory, which is its own parent.
const ROOT: u32 = 0;

/// A folder on the SD card with files that replace those of an image.
pub struct LooseFiles {
    pub file_system: Arc<dyn FileSystem>,
    pub root: PathBuf,
}

impl LooseFiles {
    /// Returns the path of a file or directory. `parent` returns the parent and the name of a
    /// directory.
    #[doc(alias = "GetPath")]
    pub(super) fn path(
        &self,
        mut directory: u32,
        name: Name,
        names: &Names,
        parent: impl Fn(u32) -> (u32, Name),
    ) -> Result<PathBuf> {
        // The names come from the end to the start, so the text is written backwards.
        let mut text = Vec::new();
        let mut add = |bytes: &[u8]| -> Result {
            text.try_reserve(bytes.len() + 1)
                .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
            text.extend(bytes.iter().rev());
            Ok(())
        };
        if name != Name::EMPTY {
            add(names.get(name))?;
            add(b"/")?;
        }
        while directory != ROOT {
            let (above, name) = parent(directory);
            add(names.get(name))?;
            add(b"/")?;
            directory = above;
        }
        add(self.root.as_path().as_bytes())?;
        text.reverse();
        Path::fixed(&text)?.to_buf()
    }
}

impl fmt::Debug for LooseFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let root = self.root.as_path().as_bytes().escape_ascii();
        f.debug_struct("LooseFiles")
            .field("root", &format_args!("\"{root}\""))
            .finish_non_exhaustive()
    }
}

/// The names of the files and directories on the SD card.
pub(super) struct LooseNames {
    /// The parent and the name of each directory.
    pub directories: Vec<(u32, Name), BuildHeap>,
    pub names: Names,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    /// A range that starts at an offset in an image.
    Image(Image, i64),
    /// A file in a directory on the SD card.
    #[doc(alias = "LooseSdFile")]
    Loose(u32, Name),
}

/// A part of the new image that comes from one place. What is not in an extent is zero.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "SourceInfo")]
pub(super) struct Extent {
    pub start: i64,
    pub size: i64,
    pub origin: Origin,
}

/// What a new image is made of. The tables are in a file at its end.
pub struct Layout {
    pub(super) header: RomFileSystemInformation,
    pub(super) extents: Vec<Extent, BuildHeap>,
    pub(super) loose: LooseNames,
    pub(super) metadata: Box<dyn File>,
    pub(super) size: i64,
}

/// A RomFS image out of the one of a program, one from the SD card, and single files from the SD
/// card.
#[doc(alias = "LayeredRomfsStorageImpl")]
pub struct LayeredRomFs {
    layout: Layout,
    original: Box<dyn Storage>,
    replacement: Option<Box<dyn Storage>>,
    loose: Option<LooseFiles>,
}

impl LayeredRomFs {
    /// Builds the tables, which can take seconds for a large game.
    ///
    /// `create_metadata` makes the file for the tables. It gets the size.
    #[doc(alias = "InitializeImpl")]
    pub fn new(
        original: Box<dyn Storage>,
        replacement: Option<Box<dyn Storage>>,
        loose: Option<LooseFiles>,
        create_metadata: impl FnOnce(i64) -> Result<Box<dyn File>>,
        heap: &BuildHeap,
    ) -> Result<Self> {
        let mut builder = Builder::new(loose.as_ref(), heap)?;
        if let Some(replacement) = &replacement {
            builder.add_image(replacement, Image::Replacement)?;
        }
        builder.add_image(&original, Image::Original)?;
        Ok(Self {
            layout: builder.build(create_metadata)?,
            original,
            replacement,
            loose,
        })
    }

    pub fn size(&self) -> i64 {
        self.layout.size
    }

    /// Reads what is there of a range. The rest of the buffer stays as it is.
    pub fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        if offset < 0 || offset >= self.size() {
            return Err(fs::INVALID_OFFSET);
        }
        let available = usize::try_from(self.size() - offset).unwrap_or(usize::MAX);
        let size = buffer.len().min(available);
        let mut buffer = &mut buffer[..size];

        let mut position = offset;
        let mut next = self
            .layout
            .extents
            .partition_point(|extent| extent.start + extent.size <= position);
        while !buffer.is_empty() {
            let size = self.read_part(position, &mut next, buffer)?;
            buffer = &mut buffer[size..];
            position += size as i64;
        }
        Ok(())
    }

    /// Reads up to where something else begins, and returns the size. `next` is the first extent that
    /// does not end before the position.
    fn read_part(&self, position: i64, next: &mut usize, buffer: &mut [u8]) -> Result<usize> {
        let header = bytemuck::bytes_of(&self.layout.header);
        let metadata_start = self.layout.header.directory_bucket_offset;
        let limit = |buffer: &[u8], size: i64| {
            usize::try_from(size).map_or(buffer.len(), |size| size.min(buffer.len()))
        };

        if let Some(header) = usize::try_from(position)
            .ok()
            .and_then(|position| header.get(position..))
            .filter(|header| !header.is_empty())
        {
            let size = header.len().min(buffer.len());
            buffer[..size].copy_from_slice(&header[..size]);
            return Ok(size);
        }
        if position >= metadata_start {
            let offset = position - metadata_start;
            self.layout.metadata.read_exact(offset, buffer)?;
            return Ok(buffer.len());
        }
        match self.layout.extents.get(*next) {
            Some(extent) if extent.start <= position => {
                let skipped = position - extent.start;
                let size = limit(buffer, extent.size - skipped);
                let buffer = &mut buffer[..size];
                match extent.origin {
                    Origin::Image(Image::Original, offset) => {
                        self.original.read(offset + skipped, buffer)?;
                    }
                    Origin::Image(Image::Replacement, offset) => {
                        let replacement = self.replacement.as_ref();
                        replacement
                            .ok_or(fs::UNEXPECTED)?
                            .read(offset + skipped, buffer)?;
                    }
                    Origin::Loose(directory, name) => {
                        self.read_loose(directory, name, skipped, buffer)?;
                    }
                }
                if size as i64 == extent.size - skipped {
                    *next += 1;
                }
                Ok(size)
            }
            extent => {
                let end = extent.map_or(metadata_start, |extent| extent.start);
                let size = limit(buffer, end - position);
                buffer[..size].fill(0);
                Ok(size)
            }
        }
    }

    fn read_loose(&self, directory: u32, name: Name, offset: i64, buffer: &mut [u8]) -> Result {
        let LooseNames { directories, names } = &self.layout.loose;
        let loose = self.loose.as_ref().ok_or(fs::UNEXPECTED)?;
        let path = loose.path(directory, name, names, |index| directories[index as usize])?;
        loose
            .file_system
            .open_file(path.as_path(), OpenMode::READ)?
            .read_exact(offset, buffer)
    }
}

impl fmt::Debug for LayeredRomFs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LayeredRomFs")
            .field("size", &self.layout.size)
            .field("extents", &self.layout.extents.len())
            .field("loose", &self.loose)
            .finish_non_exhaustive()
    }
}
