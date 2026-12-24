// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The files and the sectors of the SD card.

use core::cell::RefCell;
use core::fmt;

use ams_fat::{BlockDevice, Buffers, Dir, File, OpenFlags, Volume};
use ams_fusee_core::ini;

use crate::{Error, FileError, Heap};

/// The alignment of files in memory, which is that of a cache line. Transfers
/// without a copy need less.
const FILE_ALIGNMENT: usize = 0x40;

/// A device that the file system uses, but not alone.
#[derive(Debug)]
struct Shared<'a, D>(&'a RefCell<D>);

impl<D: BlockDevice> BlockDevice for Shared<'_, D> {
    type Error = D::Error;

    const BUFFER_ALIGNMENT: usize = D::BUFFER_ALIGNMENT;

    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), D::Error> {
        self.0.borrow_mut().read(sector, buffer)
    }

    fn write(&mut self, sector: u32, buffer: &[u8]) -> Result<(), D::Error> {
        self.0.borrow_mut().write(sector, buffer)
    }

    fn flush(&mut self) -> Result<(), D::Error> {
        self.0.borrow_mut().flush()
    }
}

/// A path that is put together from parts.
#[derive(Clone, Copy)]
pub struct Path<const SIZE: usize> {
    text: [u8; SIZE],
    len: usize,
}

impl<const SIZE: usize> Path<SIZE> {
    /// Returns nothing if the path is too long.
    pub fn new(parts: fmt::Arguments<'_>) -> Option<Self> {
        let mut path = Self {
            text: [0; SIZE],
            len: 0,
        };
        fmt::write(&mut path, parts).ok()?;
        Some(path)
    }

    pub fn as_str(&self) -> &str {
        // Only complete strings get into the path.
        core::str::from_utf8(&self.text[..self.len]).unwrap_or_default()
    }
}

impl<const SIZE: usize> fmt::Write for Path<SIZE> {
    fn write_str(&mut self, part: &str) -> fmt::Result {
        let end = self.len + part.len();
        let place = self.text.get_mut(self.len..end).ok_or(fmt::Error)?;
        place.copy_from_slice(part.as_bytes());
        self.len = end;
        Ok(())
    }
}

impl<const SIZE: usize> fmt::Debug for Path<SIZE> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_str().fmt(f)
    }
}

/// Removes the name of the SD card, which users may put into their settings.
fn without_volume(path: &str) -> &str {
    path.strip_prefix("sdmc:").unwrap_or(path)
}

fn file_size(file: &File, max: usize, name: &'static str) -> Result<usize, Error> {
    let size = usize::try_from(file.len()).ok();
    size.filter(|size| *size <= max)
        .ok_or(Error::FileSize(name, file.len()))
}

/// The SD card with its file system.
pub struct Card<'a, D> {
    device: &'a RefCell<D>,
    volume: Volume<'a, Shared<'a, D>>,
    sector_count: u32,
}

impl<D> fmt::Debug for Card<'_, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Card")
            .field("sector_count", &self.sector_count)
            .finish_non_exhaustive()
    }
}

impl<'a, D: BlockDevice<Error = ams_results::Error>> Card<'a, D> {
    #[doc(alias = "MountSdCard")]
    pub fn mount(
        device: &'a RefCell<D>,
        sector_count: u32,
        buffers: &'a mut Buffers,
    ) -> Result<Self, Error> {
        let volume = Volume::mount(Shared(device), buffers).map_err(Error::Mount)?;
        Ok(Self {
            device,
            volume,
            sector_count,
        })
    }

    /// The size of the SD card.
    pub const fn sector_count(&self) -> u32 {
        self.sector_count
    }

    /// Reads without the file system.
    pub fn read_sectors(&mut self, sector: u32, buffer: &mut [u8]) -> ams_results::Result {
        self.device.borrow_mut().read(sector, buffer)
    }

    pub fn open(&mut self, path: &str) -> Result<File, FileError> {
        self.volume
            .open_existing(without_volume(path), OpenFlags::READ)
    }

    /// Reads a part of a file. Returns whether all of it is there.
    pub fn read_at(
        &mut self,
        file: &mut File,
        offset: u64,
        buffer: &mut [u8],
    ) -> Result<bool, FileError> {
        file.seek(offset);
        self.volume.read_exact(file, buffer)
    }

    /// Reads a file to the start of the buffer, if it is there. Any error while
    /// it is opened means that it is not. `name` is for the other errors.
    pub fn read_file<'b>(
        &mut self,
        path: &str,
        buffer: &'b mut [u8],
        name: &'static str,
    ) -> Result<Option<&'b mut [u8]>, Error> {
        let Ok(mut file) = self.open(path) else {
            return Ok(None);
        };
        let size = file_size(&file, buffer.len(), name)?;
        self.volume
            .read(&mut file, &mut buffer[..size])
            .map_err(|error| Error::Read(name, error))?;
        Ok(Some(&mut buffer[..size]))
    }

    /// Like [`Self::read_file`], with memory for files of up to `size_max` bytes.
    #[doc(alias = "ReadFile")]
    pub fn load_file<'h>(
        &mut self,
        path: &str,
        size_max: usize,
        heap: &mut Heap<'h>,
        name: &'static str,
    ) -> Result<Option<&'h mut [u8]>, Error> {
        let Ok(mut file) = self.open(path) else {
            return Ok(None);
        };
        let size = file_size(&file, size_max, name)?;
        self.load(&mut file, size, heap, name).map(Some)
    }

    fn load<'h>(
        &mut self,
        file: &mut File,
        size: usize,
        heap: &mut Heap<'h>,
        name: &'static str,
    ) -> Result<&'h mut [u8], Error> {
        let buffer = heap.allocate(size, FILE_ALIGNMENT)?;
        self.volume
            .read(file, buffer)
            .map_err(|error| Error::Read(name, error))?;
        Ok(buffer)
    }

    /// Loads a file with settings, which is empty if there is none or if the card
    /// cannot read it. Of a larger file, only the first [`ini::FILE_SIZE_MAX`]
    /// bytes count.
    #[doc(alias = "ParseIniSafe")]
    pub fn load_settings<'h>(
        &mut self,
        path: &'static str,
        heap: &mut Heap<'h>,
    ) -> Result<&'h [u8], Error> {
        let Ok(mut file) = self.open(path) else {
            return Ok(&[]);
        };
        let size = file.len().min(ini::FILE_SIZE_MAX as u64) as usize;
        match self.load(&mut file, size, heap, path) {
            Ok(text) => Ok(text),
            Err(Error::Read(..)) => Ok(&[]),
            Err(error) => Err(error),
        }
    }

    #[doc(alias = "IsFileExist")]
    pub fn is_file(&mut self, path: &str) -> bool {
        let metadata = self.volume.metadata(without_volume(path));
        metadata.is_ok_and(|metadata| !metadata.is_dir())
    }

    #[doc(alias = "IsDirectoryExist")]
    pub fn is_directory(&mut self, path: &str) -> bool {
        let metadata = self.volume.metadata(without_volume(path));
        metadata.is_ok_and(|metadata| metadata.is_dir())
    }

    pub fn open_directory(&mut self, path: &str) -> Result<Dir, FileError> {
        self.volume.open_dir(path)
    }

    /// Returns the next file of a directory, with its name in `name`. Files
    /// with names that are too long are left out.
    pub fn next_file<'n>(&mut self, directory: &mut Dir, name: &'n mut [u8]) -> Option<&'n str> {
        // An error ends the search too, like in upstream.
        while let Ok(Some(entry)) = self.volume.read_dir(directory) {
            if entry.metadata.is_dir() {
                continue;
            }
            if let Some(len) = entry.name.to_str(name).map(str::len) {
                return core::str::from_utf8(&name[..len]).ok();
            }
        }
        None
    }

    pub fn create_directory(&mut self, path: &str) -> Result<(), FileError> {
        self.volume.create_dir(path)
    }

    /// Writes data to the start of a file. The flags are for the creation.
    pub fn save(&mut self, path: &str, data: &[u8], creation: OpenFlags) -> Result<(), FileError> {
        let mut file = self.volume.open(path, OpenFlags::WRITE | creation)?;
        self.volume.write(&mut file, data)?;
        self.volume.close(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestCard;

    #[test]
    fn reads_files() {
        let content: Vec<u8> = (0..5000).map(|index| index as u8).collect();
        let card = TestCard::new(&[
            ("/folder/file", &content),
            ("/empty", &[]),
            ("/big.ini", &[b'#'; 0x1_0001]),
        ]);
        let mut memory = vec![0; 0x2_0000];
        let (card, ()) = card.with(|card| {
            let mut heap = Heap::new(&mut memory);
            for path in ["/folder/file", "sdmc:/folder/file", "folder/FILE"] {
                let file = card.load_file(path, 5000, &mut heap, "file").unwrap();
                assert_eq!(file.unwrap(), content);
            }
            let mut buffer = [0xEE; 5001];
            let part = card.read_file("/folder/file", &mut buffer, "file").unwrap();
            assert_eq!(part.unwrap(), content);
            assert_eq!(buffer[5000], 0xEE);

            let missing = ["/folder", "/nothing", "/folder/file/file", "", "/a\0"];
            for path in missing {
                let file = card.load_file(path, 5000, &mut heap, "file");
                assert_eq!(file, Ok(None), "{path}");
            }
            assert_eq!(card.load_settings("/nothing", &mut heap), Ok(&[][..]));
            assert_eq!(card.load_settings("/empty", &mut heap), Ok(&[][..]));

            let size = Err(Error::FileSize("file", 5000));
            assert_eq!(
                card.load_file("/folder/file", 4999, &mut heap, "file"),
                size
            );
            let buffer = &mut buffer[..4999];
            assert_eq!(card.read_file("/folder/file", buffer, "file"), size);
            let settings = card.load_settings("/big.ini", &mut heap);
            assert_eq!(settings, Ok(&[b'#'; ini::FILE_SIZE_MAX][..]));
            let result = card.load_file("/big.ini", usize::MAX, &mut Heap::new(&mut []), "");
            assert_eq!(result, Err(Error::OutOfMemory));

            assert!(card.is_file("/folder/file") && !card.is_file("/folder"));
            assert!(card.is_directory("sdmc:/folder") && !card.is_directory("/empty"));
            assert!(!card.is_directory("/nothing") && !card.is_file("/nothing"));
        });
        assert_eq!(card.writes, 0);
    }

    #[test]
    fn reports_a_device_that_fails() {
        let mut card = TestCard::new(&[("/file", &[0xAB; 0x4000])]);
        let content = card.data.windows(512).position(|part| part == [0xAB; 512]);
        let sector = (content.unwrap() / 512) as u32;
        card.damaged = sector..sector + 1;
        card.with(|card| {
            let mut buffer = [0; 0x4000];
            let result = card.read_file("/file", &mut buffer, "file");
            assert!(matches!(
                result,
                Err(Error::Read("file", FileError::Device(_)))
            ));
            let mut memory = [0; 0x5000];
            let settings = card.load_settings("/file", &mut Heap::new(&mut memory));
            assert_eq!(settings, Ok(&[][..]));
        });
    }

    #[test]
    fn lists_files_without_directories() {
        let long = format!("/folder/{}", "\u{3042}".repeat(100));
        let card = TestCard::new(&[
            ("/folder/one.kip", &[]),
            ("/folder/directory/file", &[]),
            (&long, &[]),
            ("/folder/Two.KIP", &[]),
        ]);
        card.with(|card| {
            assert!(card.open_directory("/nothing").is_err());
            let mut folder = card.open_directory("/folder").unwrap();
            let mut name = [0; 0x100];
            for expected in [Some("one.kip"), Some("Two.KIP"), None] {
                assert_eq!(card.next_file(&mut folder, &mut name), expected);
            }
        });
    }

    #[test]
    fn saves_files() {
        let card = TestCard::new(&[("/old", b"12345")]);
        let (card, ()) = card.with(|card| {
            card.create_directory("/new").unwrap();
            for creation in [OpenFlags::CREATE_NEW, OpenFlags::OPEN_ALWAYS] {
                card.save("/new/file", b"content", creation).unwrap();
            }
            card.save("/old", b"ab", OpenFlags::OPEN_ALWAYS).unwrap();
            let result = card.save("/old", b"ab", OpenFlags::CREATE_NEW);
            assert_eq!(result, Err(FileError::AlreadyExists));
        });
        card.with(|card| {
            let mut buffer = [0; 16];
            let mut read = |path| {
                let content = card.read_file(path, &mut buffer, "").unwrap();
                content.unwrap().to_vec()
            };
            assert_eq!(read("/new/file"), b"content");
            assert_eq!(read("/old"), b"ab345");
        });
    }

    #[test]
    fn paths_have_a_limit() {
        assert_eq!(
            Path::<4>::new(format_args!("a{}", 123)).unwrap().as_str(),
            "a123"
        );
        assert!(Path::<4>::new(format_args!("a{}", 1234)).is_none());
    }
}
