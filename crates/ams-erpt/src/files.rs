// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The files of the server.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::path::PathBuf;
use ams_fs::{CreateOption, File, FileSystem, OpenMode, Path, ReadOption, WriteOption, try_buffer};
use ams_results::{Error, Result, erpt, fs};

use crate::format::Output;
use crate::{AttachmentId, ReportId};

/// Which file system a report is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    SaveData,
    /// Where the reports of Atmosphere go.
    SdCard,
}

/// Returns the name of a report. The parts of the ID are numbers in little endian.
#[doc(alias = "FileName")]
pub(crate) fn report_path(id: ReportId) -> Result<PathBuf> {
    let [a, b, c, d, e, f, g, h, i, j, node @ ..] = id.uuid().0;
    let time_low = u32::from_le_bytes([a, b, c, d]);
    let time_mid = u16::from_le_bytes([e, f]);
    let time_high = u16::from_le_bytes([g, h]);
    let [node0, node1, node2, node3, node4, node5] = node;
    let node_low = u32::from_le_bytes([node0, node1, node2, node3]);
    let node_high = u16::from_le_bytes([node4, node5]);
    PathBuf::fixed(format_args!(
        "/{time_low:08x}-{time_mid:04x}-{time_high:04x}-{i:02x}{j:02x}-{node_high:04x}{node_low:08x}"
    ))
}

/// Returns the name of an attachment.
#[doc(alias = "FileName")]
pub(crate) fn attachment_path(id: AttachmentId) -> Result<PathBuf> {
    PathBuf::fixed(format_args!("/{}.att", id.uuid()))
}

/// The file systems of the server. While the console sleeps they do not work.
#[doc(alias = "Stream")]
pub(crate) struct Files {
    pub save_data: Box<dyn FileSystem>,
    pub sd_card: Box<dyn FileSystem>,
    pub is_accessible: bool,
}

impl fmt::Debug for Files {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Files").finish_non_exhaustive()
    }
}

impl Files {
    pub fn check_access(&self) -> Result {
        if !self.is_accessible {
            return Err(erpt::INVALID_POWER_STATE);
        }
        Ok(())
    }

    fn file_system(&self, place: Place) -> Result<&dyn FileSystem> {
        self.check_access()?;
        Ok(match place {
            Place::SaveData => &*self.save_data,
            Place::SdCard => &*self.sd_card,
        })
    }

    #[doc(alias = "DeleteStream")]
    pub fn delete(&self, place: Place, path: Path<'_>) -> Result {
        self.file_system(place)?.delete_file(path)
    }

    /// Makes the changes of the save data permanent.
    #[doc(alias = "CommitStream")]
    pub fn commit(&self) -> Result {
        self.file_system(Place::SaveData)?.commit()
    }

    #[doc(alias = "GetStreamSize")]
    pub fn size(&self, place: Place, path: Path<'_>) -> Result<i64> {
        let file = self.file_system(place)?.open_file(path, OpenMode::READ)?;
        file.size()
    }

    pub fn exists(&self, place: Place, path: Path<'_>) -> bool {
        // Upstream asks for this without a look at the power state.
        let file_system = match place {
            Place::SaveData => &self.save_data,
            Place::SdCard => &self.sd_card,
        };
        file_system.entry_type(path).is_ok()
    }

    /// Opens a file for reading through a buffer.
    #[doc(alias("OpenStream", "StreamMode_Read"))]
    pub fn open(&self, place: Place, path: Path<'_>, buffer_size: usize) -> Result<Reader> {
        let file = self.file_system(place)?.open_file(path, OpenMode::READ)?;
        Ok(Reader {
            file,
            offset: 0,
            buffer: try_buffer(buffer_size, erpt::OUT_OF_MEMORY)?,
            start: 0,
            end: 0,
        })
    }

    /// Replaces a file, and writes it through a buffer.
    #[doc(alias("OpenStream", "StreamMode_Write"))]
    pub fn create(&self, place: Place, path: Path<'_>, buffer_size: usize) -> Result<Writer> {
        let file_system = self.file_system(place)?;
        let mode = OpenMode::WRITE | OpenMode::ALLOW_APPEND;
        let file = match file_system.open_file(path, mode) {
            Err(error) if error.code() == fs::PATH_NOT_FOUND => {
                file_system.create_file(path, 0, CreateOption::empty())?;
                file_system.open_file(path, mode)?
            }
            result => result?,
        };
        file.set_size(0)?;

        let mut buffer = Vec::new();
        if buffer.try_reserve_exact(buffer_size).is_err() {
            return Err(erpt::OUT_OF_MEMORY);
        }
        Ok(Writer {
            file,
            offset: 0,
            buffer,
            buffer_size,
        })
    }

    /// Writes the whole content of a file.
    pub fn write(
        &self,
        place: Place,
        path: Path<'_>,
        buffer_size: usize,
        write: impl FnOnce(&mut Writer) -> Result,
    ) -> Result {
        let mut writer = self.create(place, path, buffer_size)?;
        write(&mut writer)?;
        writer.finish()
    }

    /// Closes a file of a client.
    pub fn close(&self, reader: Reader) {
        if !self.is_accessible {
            // This would send a request to the file system server, which sleeps already.
            core::mem::forget(reader);
        }
    }
}

/// A file that is read from its start to its end.
pub(crate) struct Reader {
    file: Box<dyn File>,
    offset: i64,
    buffer: Vec<u8>,
    /// The part of the buffer that nobody has read yet.
    start: usize,
    end: usize,
}

impl fmt::Debug for Reader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader")
            .field("offset", &self.offset)
            .finish_non_exhaustive()
    }
}

impl Reader {
    /// Returns up to `max` of the next bytes. There is at least one, except at the end.
    fn next(&mut self, max: usize) -> Result<&[u8]> {
        if self.start == self.end {
            let size = self
                .file
                .read(self.offset, &mut self.buffer, ReadOption::empty())?;
            self.offset += size as i64;
            (self.start, self.end) = (0, size);
        }
        let start = self.start;
        self.start = self.end.min(start + max);
        Ok(&self.buffer[start..self.start])
    }

    /// Gives up to `size` bytes to `copy`, with their offsets, and returns how many there were.
    #[doc(alias = "ReadStream")]
    pub fn read_with(&mut self, size: usize, mut copy: impl FnMut(usize, &[u8])) -> Result<usize> {
        let mut offset = 0;
        while offset < size {
            let bytes = self.next(size - offset)?;
            if bytes.is_empty() {
                break;
            }
            copy(offset, bytes);
            offset += bytes.len();
        }
        Ok(offset)
    }

    /// Fills a buffer, or returns `error` if the file ends before that.
    pub fn read_exact(&mut self, buffer: &mut [u8], error: Error) -> Result {
        let size = self.read_with(buffer.len(), |offset, bytes| {
            buffer[offset..][..bytes.len()].copy_from_slice(bytes);
        })?;
        if size != buffer.len() {
            return Err(error);
        }
        Ok(())
    }
}

/// A file that is written from its start to its end.
pub(crate) struct Writer {
    file: Box<dyn File>,
    offset: i64,
    buffer: Vec<u8>,
    buffer_size: usize,
}

impl fmt::Debug for Writer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Writer")
            .field("offset", &self.offset)
            .finish_non_exhaustive()
    }
}

impl Output for Writer {
    #[doc(alias = "WriteStream")]
    fn write(&mut self, mut bytes: &[u8]) -> Result {
        while !bytes.is_empty() {
            let count = bytes.len().min(self.buffer_size - self.buffer.len());
            let (head, rest) = bytes.split_at(count);
            self.buffer.extend_from_slice(head);
            bytes = rest;
            if self.buffer.len() == self.buffer_size {
                self.flush()?;
            }
        }
        Ok(())
    }
}

impl Writer {
    fn flush(&mut self) -> Result {
        self.file
            .write(self.offset, &self.buffer, WriteOption::empty())?;
        self.offset += self.buffer.len() as i64;
        self.buffer.clear();
        Ok(())
    }

    /// Writes what is left in the buffer. A file without this misses its end.
    #[doc(alias = "CloseStream")]
    fn finish(mut self) -> Result {
        self.flush()?;
        self.file.flush()
    }
}
