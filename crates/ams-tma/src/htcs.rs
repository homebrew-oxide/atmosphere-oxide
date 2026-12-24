// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{
    ClientProcessId, CopyHandle, InArray, InAutoSelectBuffer, InBuffer,
    InNonSecureAutoSelectBuffer, Object, OutArray, OutAutoSelectBuffer, OutBuffer, OutCopyHandle,
    Result, interface,
};

use crate::{FcntlCommand, MessageFlags, Name, ShutdownType, SocketAddress, SocketError};

interface! {
    /// A socket.
    ///
    /// Commands return an error of the socket together with their result, which is negative if there
    /// is one. Those that wait for the computer come in pairs. The first one returns the ID of a
    /// task and an event, and the second one the result after the event.
    pub trait ISocket(0x34CF_C7C1) => SocketClient {
        [0] fn close(&self) -> Result<(SocketError, i32)>;
        [1] fn connect(&self, address: SocketAddress) -> Result<(SocketError, i32)>;
        [2] fn bind(&self, address: SocketAddress) -> Result<(SocketError, i32)>;
        [3] fn listen(&self, backlog_count: i32) -> Result<(SocketError, i32)>;
        [4] fn accept(&self) -> Result<(SocketError, Option<Object<dyn ISocket>>, SocketAddress)>;
        [5] fn recv(&self, buffer: OutAutoSelectBuffer<'_>, flags: MessageFlags)
            -> Result<(SocketError, i64)>;
        [6] fn send(&self, buffer: InAutoSelectBuffer<'_>, flags: MessageFlags)
            -> Result<(SocketError, i64)>;
        [7] fn shutdown(&self, how: ShutdownType) -> Result<(SocketError, i32)>;
        [8] fn fcntl(&self, command: FcntlCommand, value: i32) -> Result<(SocketError, i32)>;
        [9] fn accept_start(&self) -> Result<(u32, OutCopyHandle)>;
        [10] fn accept_results(&self, task_id: u32)
            -> Result<(SocketError, Option<Object<dyn ISocket>>, SocketAddress)>;
        [11] fn recv_start(&self, mem_size: i32, flags: MessageFlags)
            -> Result<(u32, OutCopyHandle)>;
        [12] fn recv_results(&self, buffer: OutAutoSelectBuffer<'_>, task_id: u32)
            -> Result<(SocketError, i64)>;
        [13] fn recv_large_start(
            &self,
            unaligned_size_start: i32,
            unaligned_size_end: i32,
            aligned_size: i64,
            mem_handle: CopyHandle,
            flags: MessageFlags,
        ) -> Result<(u32, OutCopyHandle)>;
        [14] fn send_start_old(&self, buffer: InAutoSelectBuffer<'_>, flags: MessageFlags)
            -> Result<(u32, OutCopyHandle)>;
        [15] fn send_large_start(
            &self,
            start_buffer: InAutoSelectBuffer<'_>,
            end_buffer: InAutoSelectBuffer<'_>,
            mem_handle: CopyHandle,
            aligned_size: i64,
            flags: MessageFlags,
        ) -> Result<(u32, OutCopyHandle)>;
        [16] fn send_results(&self, task_id: u32) -> Result<(SocketError, i64)>;
        /// Also returns how much a call of [`continue_send`](Self::continue_send) can have.
        [17] fn start_send(&self, size: i64, flags: MessageFlags)
            -> Result<(u32, OutCopyHandle, i64)>;
        /// Returns how much was sent, and whether the client has to wait.
        [18] fn continue_send_old(&self, buffer: InAutoSelectBuffer<'_>, task_id: u32)
            -> Result<(i64, bool)>;
        [19] fn end_send(&self, task_id: u32) -> Result<(SocketError, i64)>;
        [20] fn start_recv(&self, size: i64, flags: MessageFlags) -> Result<(u32, OutCopyHandle)>;
        [21] fn end_recv(&self, buffer: OutAutoSelectBuffer<'_>, task_id: u32)
            -> Result<(SocketError, i64)>;
        [22] fn send_start(&self, buffer: InNonSecureAutoSelectBuffer<'_>, flags: MessageFlags)
            -> Result<(u32, OutCopyHandle)>;
        /// Returns how much was sent, and whether the client has to wait.
        [23] fn continue_send(&self, buffer: InNonSecureAutoSelectBuffer<'_>, task_id: u32)
            -> Result<(i64, bool)>;
        /// Returns the number of the socket for [`IHtcsManager::start_select`].
        [130] fn get_primitive(&self) -> Result<i32>;
    }
}

interface! {
    /// Creates sockets and waits for them.
    ///
    /// The first commands are from before [`ISocket`], and no server has them anymore.
    pub trait IHtcsManager(0x91EC_D04F) => HtcsManagerClient {
        [0] fn socket(&self) -> Result<(SocketError, i32)>;
        [1] fn close(&self, desc: i32) -> Result<(SocketError, i32)>;
        [2] fn connect(&self, desc: i32, address: SocketAddress) -> Result<(SocketError, i32)>;
        [3] fn bind(&self, desc: i32, address: SocketAddress) -> Result<(SocketError, i32)>;
        [4] fn listen(&self, desc: i32, backlog_count: i32) -> Result<(SocketError, i32)>;
        [5] fn accept(&self, desc: i32) -> Result<(SocketError, i32, SocketAddress)>;
        [6] fn recv(&self, buffer: OutBuffer<'_>, desc: i32, flags: MessageFlags)
            -> Result<(SocketError, i64)>;
        [7] fn send(&self, desc: i32, buffer: InBuffer<'_>, flags: MessageFlags)
            -> Result<(SocketError, i64)>;
        [8] fn shutdown(&self, desc: i32, how: ShutdownType) -> Result<(SocketError, i32)>;
        [9] fn fcntl(&self, desc: i32, command: FcntlCommand, value: i32)
            -> Result<(SocketError, i32)>;
        [10] fn get_peer_name_any(&self) -> Result<Name>;
        [11] fn get_default_host_name(&self) -> Result<Name>;
        [12] fn create_socket_old(&self) -> Result<(SocketError, Option<Object<dyn ISocket>>)>;
        /// Without the emulation, sockets can also be used while the program is in the background.
        [13] fn create_socket(&self, enable_disconnection_emulation: bool)
            -> Result<(SocketError, Option<Object<dyn ISocket>>)>;
        [100] fn register_process_id(&self, client_pid: ClientProcessId) -> Result;
        [101] fn monitor_manager(&self, client_pid: ClientProcessId) -> Result;
        [130] fn start_select(
            &self,
            read_handles: InArray<'_, i32>,
            write_handles: InArray<'_, i32>,
            exception_handles: InArray<'_, i32>,
            tv_sec: i64,
            tv_usec: i64,
        ) -> Result<(u32, OutCopyHandle)>;
        [131] fn end_select(
            &self,
            read_handles: OutArray<'_, i32>,
            write_handles: OutArray<'_, i32>,
            exception_handles: OutArray<'_, i32>,
            task_id: u32,
        ) -> Result<(SocketError, i32)>;
    }
}
