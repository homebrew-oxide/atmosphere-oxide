// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_fs::{DirectoryEntry, DirectoryEntryType, OpenDirectoryMode, OpenMode, WriteOption};
use ams_htc::keep_connected;
use ams_htclow::{Buffers, Channel, Manager};
use ams_mem::StaticMemory;
use ams_os::thread::{JoinHandle, ThreadStorage, system};
use ams_os::{ClearMode, Event, Mutex, expect_success};
use ams_results::htcfs::{
    INVALID_ARGUMENT, INVALID_SIZE, UNEXPECTED_RESPONSE_BODY, UNEXPECTED_RESPONSE_BODY_SIZE,
};
use ams_results::{Result, fs};
use ams_sf::OutBuffer;

use crate::cache::{CACHE_SIZE, Cache};
use crate::protocol::{Header, MAX_BODY_SIZE, file_error, kind};
use crate::session::{
    Connection, DATA_CHANNEL_PARAM, LargeRead, PACKET_SIZE, RPC_CHANNEL, Session, Sink, Source,
};

/// The size of the buffer for requests, for each direction.
const CHANNEL_BUFFER_SIZE: usize = 0x1_C040;

/// The size of the buffer for large data. The computer waits when it is full.
const DATA_BUFFER_SIZE: usize = 0xC000;

const STACK_SIZE: usize = 0x4000;

const ENTRY_SIZE: usize = size_of::<DirectoryEntry>();

#[derive(Debug)]
struct State {
    connection: Option<Connection>,
    buffers: Option<Buffers>,
    data_buffer: Option<&'static mut [u8]>,
    packet: [u8; PACKET_SIZE],
    cache: Cache,
}

/// The buffers and the stack of a [`Client`]. It is separate, because all of it is zero at the
/// start.
pub struct ClientMemory {
    channel: StaticMemory<{ 2 * CHANNEL_BUFFER_SIZE }>,
    data: StaticMemory<DATA_BUFFER_SIZE>,
    state: Mutex<State>,
    monitor_thread: ThreadStorage<STACK_SIZE>,
}

impl ClientMemory {
    /// This is for a `static`. It is too large for a stack.
    #[expect(clippy::large_unopt_stack_frames, clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            channel: StaticMemory::new(),
            data: StaticMemory::new(),
            state: Mutex::new(State {
                connection: None,
                buffers: None,
                data_buffer: None,
                packet: [0; _],
                cache: Cache::new(),
            }),
            monitor_thread: ThreadStorage::new(),
        }
    }
}

impl fmt::Debug for ClientMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientMemory").finish_non_exhaustive()
    }
}

/// When a file was created, used and changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeStamps {
    pub create: u64,
    pub access: u64,
    pub modify: u64,
}

/// How many bytes there are on a disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskSpace {
    /// What the user of the computer can write.
    pub free: i64,
    pub total: i64,
    pub total_free: i64,
}

/// Files and directories of the computer.
///
/// Only one thread can use the connection at a time, others wait. Without a computer, everything
/// fails with [`TARGET_NOT_FOUND`](ams_results::fs::TARGET_NOT_FOUND). Paths are the ones of the
/// computer.
#[doc(alias = "ClientImpl")]
#[derive(Debug)]
pub struct Client {
    manager: &'static Manager,
    memory: &'static ClientMemory,
    cancel: Event,
    monitor: Mutex<Option<JoinHandle>>,
}

impl Client {
    pub const fn new(manager: &'static Manager, memory: &'static ClientMemory) -> Self {
        Self {
            manager,
            memory,
            cancel: Event::new(false, ClearMode::Manual),
            monitor: Mutex::new(None),
        }
    }

    /// Starts the thread that waits for a computer.
    pub fn start(&'static self) {
        self.cancel.clear();
        let options = system::HTC_HTCFS_MONITOR.options();
        let monitor = self
            .memory
            .monitor_thread
            .spawn(&options, || self.monitor());
        *self.monitor.lock() = Some(expect_success(monitor));
    }

    /// Ends the connection and the thread.
    #[doc(alias = "Cancel")]
    #[doc(alias = "Wait")]
    pub fn stop(&self) {
        self.cancel.signal();
        // This wakes up whoever waits for an answer.
        self.manager.channel(RPC_CHANNEL).shut_down();
        if let Some(monitor) = self.monitor.lock().take() {
            monitor.join();
        }
    }

    fn monitor(&'static self) {
        let buffers = {
            let mut state = self.memory.state.lock();
            state
                .data_buffer
                .get_or_insert_with(|| self.memory.data.take());
            state.buffers.take()
        };
        let buffers = buffers.unwrap_or_else(|| {
            let (receive, send) = self.memory.channel.take().split_at_mut(CHANNEL_BUFFER_SIZE);
            Buffers { receive, send }
        });
        let start = |channel: Channel<'static>| {
            let mut state = self.memory.state.lock();
            state.connection = Connection::set_up(channel, &mut state.packet).ok();
            if state.connection.is_none() {
                channel.shut_down();
            }
        };
        let stop = || {
            let mut state = self.memory.state.lock();
            state.connection = None;
            state.cache.clear();
        };
        let buffers = keep_connected(
            self.manager,
            RPC_CHANNEL,
            buffers,
            &self.cancel,
            start,
            stop,
        );
        self.memory.state.lock().buffers = Some(buffers);
    }

    /// Uses the connection.
    #[doc(alias = "InitializeRpcChannel")]
    fn with<R>(&self, f: impl FnOnce(Parts<'_>) -> Result<R>) -> Result<R> {
        let state = &mut *self.memory.state.lock();
        let connection = match state.connection {
            Some(connection) if !self.cancel.try_wait() => connection,
            _ => return Err(fs::TARGET_NOT_FOUND),
        };
        f(Parts {
            session: Session {
                connection,
                packet: &mut state.packet,
            },
            data_buffer: &mut state.data_buffer,
            cache: &mut state.cache,
        })
        .map_err(file_error)
    }

    fn call(&self, kind: u16, params: &[i64], body: &[u8]) -> Result<Header> {
        self.with(|mut parts| parts.session.call(kind, params, body))
    }

    fn call_with_paths(&self, kind: u16, old: &[u8], new: &[u8], is_exact: bool) -> Result {
        let params = [old.len() as i64, new.len() as i64, is_exact.into()];
        self.with(|Parts { mut session, .. }| {
            let write = |out: &mut [u8]| {
                let (first, second) = out.split_at_mut(old.len());
                first.copy_from_slice(old);
                second.copy_from_slice(new);
            };
            let size = old.len() + new.len();
            session.call_with(kind, &params, size, write).map(drop)
        })
    }

    pub fn open_file(
        &'static self,
        path: &[u8],
        mode: OpenMode,
        is_case_sensitive: bool,
    ) -> Result<OpenFile> {
        let params = [
            mode.bits().into(),
            is_case_sensitive.into(),
            CACHE_SIZE as i64,
        ];
        self.with(
            |Parts {
                 mut session, cache, ..
             }| {
                cache.clear();
                let write = |out: &mut [u8]| out.copy_from_slice(path);
                let (answer, size) =
                    session.request(kind::OPEN_FILE, &params, path.len(), write)?;
                answer.check()?;
                let [_, _, handle, has_data, file_size] = answer.params;
                let handle = handle as i32;
                if has_data != 0 {
                    cache.record(handle, file_size, &session.packet[..size]);
                }
                Ok(OpenFile {
                    client: self,
                    handle,
                })
            },
        )
    }

    pub fn open_directory(
        &'static self,
        path: &[u8],
        mode: OpenDirectoryMode,
        is_case_sensitive: bool,
    ) -> Result<OpenDirectory> {
        // Upstream has a signed number here.
        let params = [(mode.bits() as i32).into(), is_case_sensitive.into()];
        let answer = self.call(kind::OPEN_DIRECTORY, &params, path)?;
        Ok(OpenDirectory {
            client: self,
            handle: answer.params[2] as i32,
        })
    }

    pub fn file_exists(&self, path: &[u8], is_case_sensitive: bool) -> Result<bool> {
        let answer = self.call(kind::FILE_EXISTS, &[is_case_sensitive.into()], path)?;
        Ok(answer.params[2] != 0)
    }

    pub fn directory_exists(&self, path: &[u8], is_case_sensitive: bool) -> Result<bool> {
        let answer = self.call(kind::DIRECTORY_EXISTS, &[is_case_sensitive.into()], path)?;
        Ok(answer.params[2] != 0)
    }

    #[doc(alias = "GetEntryType")]
    pub fn entry_type(&self, path: &[u8], is_case_sensitive: bool) -> Result<DirectoryEntryType> {
        let answer = self.call(kind::GET_ENTRY_TYPE, &[is_case_sensitive.into()], path)?;
        Ok(DirectoryEntryType(answer.params[2] as u32))
    }

    pub fn create_file(&self, path: &[u8], size: i64, is_case_sensitive: bool) -> Result {
        let params = [size, is_case_sensitive.into()];
        self.call(kind::CREATE_FILE, &params, path).map(drop)
    }

    pub fn create_directory(&self, path: &[u8], is_case_sensitive: bool) -> Result {
        let params = [is_case_sensitive.into()];
        self.call(kind::CREATE_DIRECTORY, &params, path).map(drop)
    }

    pub fn delete_file(&self, path: &[u8], is_case_sensitive: bool) -> Result {
        let params = [is_case_sensitive.into()];
        self.call(kind::DELETE_FILE, &params, path).map(drop)
    }

    pub fn delete_directory(
        &self,
        path: &[u8],
        recursively: bool,
        is_case_sensitive: bool,
    ) -> Result {
        let params = [recursively.into(), is_case_sensitive.into()];
        self.call(kind::DELETE_DIRECTORY, &params, path).map(drop)
    }

    pub fn rename_file(&self, old: &[u8], new: &[u8], is_case_sensitive: bool) -> Result {
        self.call_with_paths(kind::RENAME_FILE, old, new, is_case_sensitive)
    }

    pub fn rename_directory(&self, old: &[u8], new: &[u8], is_case_sensitive: bool) -> Result {
        self.call_with_paths(kind::RENAME_DIRECTORY, old, new, is_case_sensitive)
    }

    #[doc(alias = "GetFileTimeStamp")]
    pub fn time_stamps(&self, path: &[u8], is_case_sensitive: bool) -> Result<TimeStamps> {
        let params = [is_case_sensitive.into()];
        let answer = self.call(kind::GET_FILE_TIME_STAMP, &params, path)?;
        let [_, _, create, access, modify] = answer.params.map(|param| param as u64);
        Ok(TimeStamps {
            create,
            access,
            modify,
        })
    }

    #[doc(alias = "GetDiskFreeSpace")]
    pub fn disk_space(&self, path: &[u8]) -> Result<DiskSpace> {
        let answer = self.call(kind::GET_DISK_FREE_SPACE, &[], path)?;
        let [_, _, free, total, total_free] = answer.params;
        Ok(DiskSpace {
            free,
            total,
            total_free,
        })
    }

    /// Writes the path with the case that it has on the computer, and a zero after it.
    ///
    /// # Errors
    ///
    /// [`TARGET_NOT_FOUND`](ams_results::fs::TARGET_NOT_FOUND) also if `out` is too small.
    #[doc(alias = "GetCaseSensitivePath")]
    pub fn case_sensitive_path(&self, path: &[u8], out: OutBuffer<'_>) -> Result {
        if out.is_empty() {
            return Err(file_error(INVALID_ARGUMENT));
        }
        let size = out.len();
        self.text(
            kind::GET_CASE_SENSITIVE_PATH,
            path,
            Header::check,
            out,
            size,
        )
    }

    /// Writes the directory of the program on the computer to the first `max_size` bytes of `out`,
    /// and a zero after it.
    ///
    /// # Errors
    ///
    /// [`TARGET_NOT_FOUND`](ams_results::fs::TARGET_NOT_FOUND) also if `out` is too small.
    #[doc(alias = "GetWorkingDirectory")]
    pub fn working_directory(&self, out: OutBuffer<'_>, max_size: usize) -> Result {
        let size = max_size.min(out.len());
        let check = Header::check_status;
        self.text(kind::GET_WORKING_DIRECTORY, &[], check, out, size)
    }

    fn text(
        &self,
        kind: u16,
        path: &[u8],
        check: impl FnOnce(&Header) -> Result,
        mut out: OutBuffer<'_>,
        max_size: usize,
    ) -> Result {
        self.with(|Parts { mut session, .. }| {
            let (_, size) = session.read(kind, &[], path, check)?;
            if size >= max_size {
                return Err(UNEXPECTED_RESPONSE_BODY_SIZE);
            }
            out.copy_from(&session.packet[..size]);
            out.write(size, &0u8);
            Ok(())
        })
    }

    #[doc(alias = "GetWorkingDirectorySize")]
    pub fn working_directory_size(&self) -> Result<i32> {
        let kind = kind::GET_WORKING_DIRECTORY_SIZE;
        self.with(|Parts { mut session, .. }| {
            let (answer, _) = session.read(kind, &[], &[], Header::check_status)?;
            i32::try_from(answer.params[1]).map_err(|_| INVALID_SIZE)
        })
    }

    fn priority(&self, kind: u16, handle: i32) -> Result<i32> {
        self.with(|Parts { mut session, .. }| {
            let answer = session.call_without_result(kind, &[handle.into()])?;
            Ok(answer.params[1] as i32)
        })
    }

    fn set_priority(&self, kind: u16, handle: i32, priority: i32) -> Result {
        let params = [handle.into(), priority.into()];
        self.with(|Parts { mut session, .. }| session.call_without_result(kind, &params).map(drop))
    }
}

/// What a request can use.
struct Parts<'a> {
    session: Session<'a>,
    data_buffer: &'a mut Option<&'static mut [u8]>,
    cache: &'a mut Cache,
}

/// A file, which closes when it is dropped.
///
/// It can also be used as an [`ams_fs::File`].
#[doc(alias = "FileServiceObject")]
#[derive(Debug)]
pub struct OpenFile {
    client: &'static Client,
    handle: i32,
}

impl OpenFile {
    /// Does something that changes the file.
    fn change(&self, kind: u16, params: &[i64]) -> Result {
        self.client.with(
            |Parts {
                 mut session, cache, ..
             }| {
                cache.invalidate(self.handle);
                session.call(kind, params, &[]).map(drop)
            },
        )
    }

    /// Reads up to `size` bytes and returns how many there were. `sink` gets them with their offset
    /// from the first one. It can get some even if there is an error.
    pub fn read_with(&self, offset: i64, size: usize, sink: Sink<'_>) -> Result<usize> {
        let params = [self.handle.into(), offset, size as i64, DATA_CHANNEL_PARAM];
        self.client.with(|parts| {
            let Parts {
                mut session,
                data_buffer,
                cache,
            } = parts;
            if size >= MAX_BODY_SIZE {
                let read = LargeRead {
                    kind: kind::READ_FILE_LARGE,
                    params: &params,
                    element_size: 1,
                    max_count: size,
                    bad_count: UNEXPECTED_RESPONSE_BODY_SIZE,
                };
                return session.read_large(self.client.manager, data_buffer, &read, sink);
            }
            if let Some(data) = cache.read(self.handle, offset, size) {
                sink(0, data);
                return Ok(size);
            }
            let (_, read) = session.read(kind::READ_FILE, &params[..3], &[], Header::check)?;
            if read > size {
                return Err(UNEXPECTED_RESPONSE_BODY_SIZE);
            }
            sink(0, &session.packet[..read]);
            Ok(read)
        })
    }

    /// Writes `size` bytes. `source` writes them to memory for the offset from the first one.
    pub fn write_with(
        &self,
        offset: i64,
        size: usize,
        option: WriteOption,
        source: Source<'_>,
    ) -> Result {
        let params = [self.handle.into(), option.bits().into(), offset];
        self.client.with(|parts| {
            let Parts {
                mut session,
                data_buffer,
                cache,
            } = parts;
            cache.invalidate(self.handle);
            if size >= MAX_BODY_SIZE {
                return session.write_large(self.client.manager, data_buffer, params, size, source);
            }
            let write = |out: &mut [u8]| source(0, out);
            session
                .call_with(kind::WRITE_FILE, &params, size, write)
                .map(drop)
        })
    }

    #[doc(alias = "GetFileSize")]
    pub fn size(&self) -> Result<i64> {
        self.client.with(
            |Parts {
                 mut session, cache, ..
             }| {
                if let Some(size) = cache.file_size(self.handle) {
                    return Ok(size);
                }
                let answer = session.call(kind::GET_FILE_SIZE, &[self.handle.into()], &[])?;
                Ok(answer.params[2])
            },
        )
    }

    #[doc(alias = "SetFileSize")]
    pub fn set_size(&self, size: i64) -> Result {
        self.change(kind::SET_FILE_SIZE, &[self.handle.into(), size])
    }

    #[doc(alias = "FlushFile")]
    pub fn flush(&self) -> Result {
        self.client
            .call(kind::FLUSH_FILE, &[self.handle.into()], &[])
            .map(drop)
    }

    #[doc(alias = "GetPriorityForFile")]
    pub fn priority(&self) -> Result<i32> {
        self.client
            .priority(kind::GET_PRIORITY_FOR_FILE, self.handle)
    }

    #[doc(alias = "SetPriorityForFile")]
    pub fn set_priority(&self, priority: i32) -> Result {
        self.client
            .set_priority(kind::SET_PRIORITY_FOR_FILE, self.handle, priority)
    }
}

impl Drop for OpenFile {
    fn drop(&mut self) {
        // Nobody is left to learn about an error.
        let _ = self.change(kind::CLOSE_FILE, &[self.handle.into()]);
    }
}

/// A directory, which closes when it is dropped.
///
/// It can also be used as an [`ams_fs::Directory`].
#[doc(alias = "DirectoryServiceObject")]
#[derive(Debug)]
pub struct OpenDirectory {
    client: &'static Client,
    handle: i32,
}

impl OpenDirectory {
    /// Reads up to `max_count` entries and returns how many there were. `sink` gets the bytes of
    /// them with their offset from the first one. It can get some even if there is an error.
    pub fn read_with(&self, max_count: usize, sink: Sink<'_>) -> Result<usize> {
        let max_size = max_count
            .checked_mul(ENTRY_SIZE)
            .ok_or(file_error(INVALID_ARGUMENT))?;
        let params = [self.handle.into(), max_count as i64, DATA_CHANNEL_PARAM];
        self.client.with(|parts| {
            let Parts {
                mut session,
                data_buffer,
                ..
            } = parts;
            if max_size >= MAX_BODY_SIZE {
                let read = LargeRead {
                    kind: kind::READ_DIRECTORY_LARGE,
                    params: &params,
                    element_size: ENTRY_SIZE,
                    max_count,
                    bad_count: UNEXPECTED_RESPONSE_BODY,
                };
                return session.read_large(self.client.manager, data_buffer, &read, sink);
            }
            let (answer, size) = session.request(kind::READ_DIRECTORY, &params[..2], 0, |_| {})?;
            answer.check()?;
            // The computer always sends all of the memory.
            let count = usize::try_from(answer.params[2]).ok();
            match count.filter(|count| *count <= max_count && size == max_size) {
                Some(count) => {
                    sink(0, &session.packet[..size]);
                    Ok(count)
                }
                None => Err(UNEXPECTED_RESPONSE_BODY),
            }
        })
    }

    #[doc(alias = "GetEntryCount")]
    pub fn entry_count(&self) -> Result<i64> {
        let params = [self.handle.into()];
        let answer = self.client.call(kind::GET_ENTRY_COUNT, &params, &[])?;
        Ok(answer.params[2])
    }

    #[doc(alias = "GetPriorityForDirectory")]
    pub fn priority(&self) -> Result<i32> {
        self.client
            .priority(kind::GET_PRIORITY_FOR_DIRECTORY, self.handle)
    }

    #[doc(alias = "SetPriorityForDirectory")]
    pub fn set_priority(&self, priority: i32) -> Result {
        self.client
            .set_priority(kind::SET_PRIORITY_FOR_DIRECTORY, self.handle, priority)
    }
}

impl Drop for OpenDirectory {
    fn drop(&mut self) {
        // Nobody is left to learn about an error.
        let params = [self.handle.into()];
        let _ = self.client.call(kind::CLOSE_DIRECTORY, &params, &[]);
    }
}
