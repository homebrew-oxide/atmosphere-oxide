// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::{AtomicBool, Ordering};

use ams_fs::{Directory, DirectoryEntry, DirectoryEntryType, File, OpenDirectoryMode, OpenMode};
use ams_fs_client as files;
use ams_fs_client::{DirectoryHandle, FileHandle};
use ams_host_socket::HostConnection;
use ams_os::sync::{Mutex, RwLock};
use ams_results::{Error, RangedError, Result, fs};
use ams_util::format_to;
use bytemuck::{AnyBitPattern, NoUninit, Zeroable, bytes_of, cast_slice, cast_slice_mut};

use crate::packet::*;

/// The name of the SD card in paths.
pub const MOUNT_NAME: &str = "sd";

/// How many files can be open.
pub const FILE_COUNT_MAX: usize = 0x80;
/// How many directories can be open.
pub const DIRECTORY_COUNT_MAX: usize = 0x80;

const PROTOCOL_VERSION: u32 = 1;

const ENTRY_SIZE: usize = size_of::<DirectoryEntry>();

/// Why a request does not get the usual answer.
enum Stop {
    /// It gets an error.
    Error(Error),
    /// It has been answered already.
    Answered,
    /// The connection does not work, or the computer does not follow the protocol.
    Disconnect,
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

impl From<RangedError> for Stop {
    fn from(error: RangedError) -> Self {
        Self::Error(error.into())
    }
}

/// The size of the answer in the buffer.
type Answer = core::result::Result<usize, Stop>;

/// What the computer has open. Handles are positions in the lists.
struct OpenEntries {
    files: [Option<FileHandle>; FILE_COUNT_MAX],
    directories: [Option<DirectoryHandle>; DIRECTORY_COUNT_MAX],
}

impl OpenEntries {
    const fn new() -> Self {
        Self {
            files: [const { None }; _],
            directories: [const { None }; _],
        }
    }
}

fn insert<T>(places: &mut [Option<T>], entry: T) -> Result<u64> {
    let free = places.iter().position(Option::is_none);
    let index = free.ok_or(fs::OPEN_COUNT_LIMIT)?;
    places[index] = Some(entry);
    Ok(index as u64)
}

fn place<T>(places: &mut [Option<T>], handle: u64) -> Result<&mut Option<T>> {
    let place = usize::try_from(handle)
        .ok()
        .and_then(|index| places.get_mut(index));
    Ok(place.ok_or(fs::DATA_CORRUPTED)?)
}

fn find<T>(places: &mut [Option<T>], handle: u64) -> Result<&T> {
    Ok(place(places, handle)?.as_ref().ok_or(fs::DATA_CORRUPTED)?)
}

fn take<T>(places: &mut [Option<T>], handle: u64) -> Result<T> {
    Ok(place(places, handle)?.take().ok_or(fs::DATA_CORRUPTED)?)
}

/// Does what the computer asks for.
#[doc(alias = "FileServerProcessor")]
pub struct Processor {
    mount: fn() -> Result,
    is_inserted: AtomicBool,
    /// Requests hold it for reading, so the SD card stays mounted while they use it.
    is_mounted: RwLock<bool>,
    open: Mutex<OpenEntries>,
    /// Keeps the parts of an answer together.
    answering: Mutex<()>,
}

impl Processor {
    pub const fn new(mount: fn() -> Result) -> Self {
        Self {
            mount,
            is_inserted: AtomicBool::new(false),
            is_mounted: RwLock::new(false),
            open: Mutex::new(OpenEntries::new()),
            answering: Mutex::new(()),
        }
    }

    pub fn set_inserted(&self, is_inserted: bool) {
        self.is_inserted.store(is_inserted, Ordering::Relaxed);
    }

    fn is_inserted(&self) -> bool {
        self.is_inserted.load(Ordering::Relaxed)
    }

    /// Closes everything and unmounts the SD card if it is mounted.
    pub fn unmount(&self) {
        let mut is_mounted = self.is_mounted.write();
        if *is_mounted {
            let mut open = self.open.lock();
            open.files.fill_with(|| None);
            open.directories.fill_with(|| None);
            drop(open);
            files::unmount(MOUNT_NAME);
            *is_mounted = false;
        }
    }

    /// Answers a request, and returns whether the connection can go on.
    ///
    /// The buffer starts with the body of the request, which fits, and takes the one of the answer.
    /// It is aligned like a [`DirectoryEntry`].
    #[doc(alias = "ProcessRequest")]
    pub fn process(
        &self,
        request: &RequestHeader,
        buffer: &mut [u8],
        connection: &dyn HostConnection,
    ) -> bool {
        let answer = match request.packet_type {
            PacketType::CONNECT => Ok(self.connect(buffer)),
            PacketType::DISCONNECT => {
                self.unmount();
                Ok(0)
            }
            _ => self.use_card(request, buffer, connection),
        };
        let (result, size) = match answer {
            Ok(size) => (Ok(()), size),
            Err(Stop::Error(error)) => (Err(error), 0),
            Err(Stop::Answered) => return true,
            Err(Stop::Disconnect) => return false,
        };
        let header = ResponseHeader {
            request_id: request.request_id,
            result: Error::raw_result(result),
            body_size: size as u32,
        };
        let _guard = self.answering.lock();
        connection.send_all(bytes_of(&header)) && connection.send_all(&buffer[..size])
    }

    fn connect(&self, buffer: &mut [u8]) -> usize {
        let mut is_mounted = self.is_mounted.write();
        if *is_mounted {
            return 0;
        }
        *is_mounted = (self.mount)().is_ok();
        let buffer_size = buffer.len();
        format_to(
            &mut buffer[..0x100],
            format_args!(
                "{{\"bufferSize\":{buffer_size}, \"sdcardMounted\":{is_mounted}, \
                 \"sdcardInserted\":{is_inserted}, \"version\":{PROTOCOL_VERSION}}}",
                is_mounted = *is_mounted,
                is_inserted = self.is_inserted(),
            ),
        )
    }

    fn use_card(
        &self,
        request: &RequestHeader,
        buffer: &mut [u8],
        connection: &dyn HostConnection,
    ) -> Answer {
        let is_mounted = self.is_mounted.read();
        if *is_mounted && self.is_inserted() {
            return self.run(request, buffer, connection);
        }
        drop(is_mounted);
        self.unmount();
        Err(fs::SD_CARD_ACCESS_FAILED.into())
    }

    fn run(
        &self,
        request: &RequestHeader,
        buffer: &mut [u8],
        connection: &dyn HostConnection,
    ) -> Answer {
        let body = &buffer[..request.body_size as usize];
        match request.packet_type {
            PacketType::CREATE_DIRECTORY => files::create_directory(only_path(body)?)?,
            PacketType::DELETE_DIRECTORY => files::delete_directory(only_path(body)?)?,
            PacketType::DELETE_DIRECTORY_RECURSIVELY => {
                files::delete_directory_recursively(only_path(body)?)?;
            }
            PacketType::OPEN_DIRECTORY => {
                let (params, rest) = split::<OpenDirectoryParams>(body)?;
                let directory = files::open_directory(path(rest, params.path_len)?, params.mode)?;
                let handle = insert(&mut self.open.lock().directories, directory)?;
                return Ok(put(buffer, &handle));
            }
            PacketType::CLOSE_DIRECTORY => {
                let handle = only(body)?;
                drop(take(&mut self.open.lock().directories, handle)?);
            }
            PacketType::RENAME_DIRECTORY => {
                let (old_path, new_path) = two_paths(body)?;
                files::rename_directory(old_path, new_path)?;
            }
            PacketType::CREATE_FILE => {
                let (params, rest) = split::<CreateFileParams>(body)?;
                files::create_file(path(rest, params.path_len)?, params.size, params.option)?;
            }
            PacketType::DELETE_FILE => files::delete_file(only_path(body)?)?,
            PacketType::OPEN_FILE => {
                let (params, rest) = split::<OpenFileParams>(body)?;
                let file = files::open_file(path(rest, params.path_len)?, params.mode)?;
                let handle = insert(&mut self.open.lock().files, file)?;
                return Ok(put(buffer, &handle));
            }
            PacketType::FLUSH_FILE => {
                let handle = only(body)?;
                find(&mut self.open.lock().files, handle)?.flush()?;
            }
            PacketType::CLOSE_FILE => {
                let handle = only(body)?;
                drop(take(&mut self.open.lock().files, handle)?);
            }
            PacketType::RENAME_FILE => {
                let (old_path, new_path) = two_paths(body)?;
                files::rename_file(old_path, new_path)?;
            }
            PacketType::READ_FILE => {
                let params = only::<ReadFileParams>(body)?;
                let data = &mut buffer[size_of::<u64>()..];
                let data = usize::try_from(params.size)
                    .ok()
                    .and_then(|size| data.get_mut(..size))
                    .ok_or(fs::DATA_CORRUPTED)?;
                let mut open = self.open.lock();
                let file = find(&mut open.files, params.handle)?;
                let size = file.read(params.offset, data, Default::default())?;
                return Ok(put(buffer, &(size as u64)) + size);
            }
            PacketType::WRITE_FILE => {
                let (params, data) = split::<WriteFileParams>(body)?;
                if data.len() as u64 != params.size {
                    return Err(Stop::Disconnect);
                }
                let mut open = self.open.lock();
                let file = find(&mut open.files, params.handle)?;
                file.write(params.offset, data, params.option)?;
            }
            PacketType::GET_ENTRY_TYPE => {
                let entry_type = files::entry_type(only_path(body)?)?;
                return Ok(put(buffer, &entry_type));
            }
            PacketType::READ_DIRECTORY => {
                let params = only::<ReadDirectoryParams>(body)?;
                let entries = entries(&mut buffer[size_of::<i64>()..]);
                let entries = usize::try_from(params.count)
                    .ok()
                    .and_then(|count| entries.get_mut(..count))
                    .ok_or(fs::DATA_CORRUPTED)?;
                let mut open = self.open.lock();
                let count = find(&mut open.directories, params.handle)?.read(entries)?;
                return Ok(put(buffer, &(count as i64)) + count * ENTRY_SIZE);
            }
            PacketType::GET_FILE_SIZE => {
                let handle = only(body)?;
                let size = find(&mut self.open.lock().files, handle)?.size()?;
                return Ok(put(buffer, &size));
            }
            PacketType::SET_FILE_SIZE => {
                let params = only::<SetFileSizeParams>(body)?;
                find(&mut self.open.lock().files, params.handle)?.set_size(params.size)?;
            }
            PacketType::GET_TOTAL_SPACE_SIZE => {
                let size = files::total_space_size(only_path(body)?)?;
                return Ok(put(buffer, &size));
            }
            PacketType::GET_FREE_SPACE_SIZE => {
                let size = files::free_space_size(only_path(body)?)?;
                return Ok(put(buffer, &size));
            }
            PacketType::STAT => {
                let stat = stat(only_path(body)?)?;
                return Ok(put(buffer, &stat));
            }
            PacketType::LIST_DIRECTORY => {
                let directory = files::open_directory(only_path(body)?, OpenDirectoryMode::ALL)?;
                return self.list(&directory, request.request_id, buffer, connection);
            }
            _ => return Err(Stop::Disconnect),
        }
        Ok(0)
    }

    /// Answers with all entries of a directory, in several parts if they do not fit in the buffer.
    fn list(
        &self,
        directory: &DirectoryHandle,
        request_id: u64,
        buffer: &mut [u8],
        connection: &dyn HostConnection,
    ) -> Answer {
        const HEADER_SIZE: usize = size_of::<ListHeader>();

        let count = directory.entry_count()?;
        let Some(size) = usize::try_from(count)
            .ok()
            .and_then(|count| count.checked_mul(ENTRY_SIZE))
            .filter(|size| *size <= u32::MAX as usize - HEADER_SIZE)
        else {
            return Err(Stop::Disconnect);
        };

        if HEADER_SIZE + size <= buffer.len() {
            let count = directory.read(entries(&mut buffer[HEADER_SIZE..][..size]))?;
            let size = count * ENTRY_SIZE;
            let header = ListHeader {
                count: count as i64,
                size: size as u64,
            };
            return Ok(put(buffer, &header) + size);
        }

        let response = ResponseHeader {
            request_id,
            result: 0,
            body_size: (HEADER_SIZE + size) as u32,
        };
        let header = ListHeader {
            count,
            size: size as u64,
        };
        let send = |data: &[u8]| match connection.send_all(data) {
            true => Ok(()),
            false => Err(Stop::Disconnect),
        };
        let _guard = self.answering.lock();
        send(bytes_of(&response))?;
        send(bytes_of(&header))?;
        let entries = entries(buffer);
        let mut remaining = size / ENTRY_SIZE;
        while remaining > 0 {
            let limit = remaining.min(entries.len());
            // The computer knows the size already, so there is no way to tell it about an error or
            // about files that are gone.
            let Ok(count @ 1..) = directory.read(&mut entries[..limit]) else {
                return Err(Stop::Disconnect);
            };
            send(cast_slice(&entries[..count]))?;
            remaining -= count;
        }
        Err(Stop::Answered)
    }
}

fn stat(path: &[u8]) -> Result<Stat> {
    let mut stat = Stat {
        entry_type: files::entry_type(path)?,
        ..Stat::zeroed()
    };
    if stat.entry_type == DirectoryEntryType::FILE {
        match files::open_file(path, OpenMode::READ) {
            Ok(file) => stat.file_size = file.size()?,
            Err(error) if error.code() == fs::TARGET_LOCKED => {}
            Err(error) => return Err(error),
        }
        stat.time_stamp = files::file_time_stamp(path)?;
    }
    Ok(stat)
}

/// Returns the room for entries in a buffer.
fn entries(buffer: &mut [u8]) -> &mut [DirectoryEntry] {
    let size = buffer.len() - buffer.len() % ENTRY_SIZE;
    cast_slice_mut(&mut buffer[..size])
}

/// Puts a value at the start of the buffer, and returns its size.
fn put<T: NoUninit>(buffer: &mut [u8], value: &T) -> usize {
    let bytes = bytes_of(value);
    buffer[..bytes.len()].copy_from_slice(bytes);
    bytes.len()
}

fn split<T: AnyBitPattern>(body: &[u8]) -> core::result::Result<(T, &[u8]), Stop> {
    let (params, rest) = body
        .split_at_checked(size_of::<T>())
        .ok_or(Stop::Disconnect)?;
    Ok((bytemuck::pod_read_unaligned(params), rest))
}

/// Returns the parameters of a request that has nothing else.
fn only<T: AnyBitPattern>(body: &[u8]) -> core::result::Result<T, Stop> {
    match split(body)? {
        (params, []) => Ok(params),
        _ => Err(Stop::Disconnect),
    }
}

/// Returns a path, which has to be everything that is left. It ends before its first zero.
fn path(rest: &[u8], len: u32) -> core::result::Result<&[u8], Stop> {
    if rest.len() != len as usize {
        return Err(Stop::Disconnect);
    }
    Ok(until_zero(rest))
}

/// Returns the path of a request that has nothing else.
fn only_path(body: &[u8]) -> core::result::Result<&[u8], Stop> {
    let (len, rest) = split(body)?;
    path(rest, len)
}

fn two_paths(body: &[u8]) -> core::result::Result<(&[u8], &[u8]), Stop> {
    let (params, rest) = split::<RenameParams>(body)?;
    let (old_path, new_path) = rest
        .split_at_checked(params.old_len as usize)
        .ok_or(Stop::Disconnect)?;
    Ok((until_zero(old_path), path(new_path, params.new_len)?))
}

fn until_zero(bytes: &[u8]) -> &[u8] {
    bytes.split(|byte| *byte == 0).next().unwrap_or_default()
}
