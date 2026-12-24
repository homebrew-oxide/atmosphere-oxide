// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::vec::Vec;

use ams_fs::{File, FileSystem, OpenMode, Path, ReadOption, try_buffer};
use ams_results::{Error, Result, fs};

/// The only file in each of the data.
#[doc(alias("SystemDataFileName", "SystemSaveDataFileName"))]
pub(crate) const FILE_PATH: Path<'static> = Path::from_static("/file");

/// A file with entries.
pub(crate) trait Data {
    /// Fills the whole buffer.
    fn read(&mut self, offset: i64, buffer: &mut [u8]) -> Result;
}

/// Reads one value of a file after the other.
pub(crate) struct Reader<'a> {
    data: &'a mut dyn Data,
    pub(crate) offset: i64,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(data: &'a mut dyn Data) -> Self {
        Self { data, offset: 0 }
    }

    pub(crate) fn read(&mut self, buffer: &mut [u8]) -> Result {
        self.data.read(self.offset, buffer)?;
        self.offset += buffer.len() as i64;
        Ok(())
    }

    pub(crate) fn read_u8(&mut self) -> Result<u8> {
        let mut value = [0];
        self.read(&mut value)?;
        Ok(value[0])
    }

    pub(crate) fn read_u32(&mut self) -> Result<u32> {
        let mut value = [0; 4];
        self.read(&mut value)?;
        Ok(u32::from_le_bytes(value))
    }

    /// Reads as many bytes as wanted, or returns `error` when there is no memory for them.
    #[doc(alias = "ReadDataToHeap")]
    pub(crate) fn read_bytes(&mut self, size: usize, error: Error) -> Result<Vec<u8>> {
        let mut bytes = try_buffer(size, error)?;
        self.read(&mut bytes)?;
        Ok(bytes)
    }
}

/// Copies the start of a file to the buffer. Returns the size, which does not count what follows the
/// last entry.
#[doc(alias = "ReadAllBytes")]
pub(crate) fn read_all_bytes(data: &mut dyn Data, buffer: &mut [u8]) -> Result<usize> {
    let size = Reader::new(data).read_u32()? as usize;
    let size = size.min(buffer.len());
    data.read(0, &mut buffer[..size])?;
    Ok(size)
}

/// Fills the whole buffer from a file.
pub(crate) fn read_file(file: &dyn File, offset: i64, buffer: &mut [u8]) -> Result {
    match file.read(offset, buffer, ReadOption::empty())? == buffer.len() {
        true => Ok(()),
        false => Err(fs::OUT_OF_RANGE),
    }
}

/// The file of a system data. It reads larger parts at once, because the entries are small.
#[doc(alias("SystemData", "LazyFileAccessor"))]
pub(crate) struct SystemDataFile {
    file: Box<dyn File>,
    cache: Vec<u8>,
    cache_offset: i64,
}

impl SystemDataFile {
    const CACHE_SIZE: usize = 0x4000;

    #[doc(alias = "OpenToRead")]
    pub(crate) fn open(file_system: &dyn FileSystem) -> Result<Self> {
        Ok(Self {
            file: file_system.open_file(FILE_PATH, OpenMode::READ)?,
            cache: Vec::new(),
            cache_offset: 0,
        })
    }

    #[doc(alias = "GetCache")]
    fn cached(&self, offset: i64, size: usize) -> Option<&[u8]> {
        let start = usize::try_from(offset - self.cache_offset).ok()?;
        self.cache.get(start..)?.get(..size)
    }
}

impl Data for SystemDataFile {
    fn read(&mut self, offset: i64, buffer: &mut [u8]) -> Result {
        if self.cached(offset, buffer.len()).is_none() {
            let left = self.file.size()?.saturating_sub(offset);
            let left = usize::try_from(left).unwrap_or(0);
            if buffer.len() > left.min(Self::CACHE_SIZE) {
                return read_file(&*self.file, offset, buffer);
            }
            self.cache.resize(left.min(Self::CACHE_SIZE), 0);
            let result = read_file(&*self.file, offset, &mut self.cache);
            if result.is_err() {
                self.cache.clear();
            }
            result?;
            self.cache_offset = offset;
        }
        let bytes = self.cached(offset, buffer.len());
        buffer.copy_from_slice(bytes.expect("the cache has these bytes now"));
        Ok(())
    }
}
