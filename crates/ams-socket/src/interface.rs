// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands of the service that the client uses.
//!
//! Most of them return a number, which is negative after an error, and the number of the error.

use ams_sf::{
    AppletResourceUserId, ClientProcessId, CopyHandle, InAutoSelectBuffer, OutAutoSelectBuffer,
    Result, interface, values,
};
use bytemuck::{Pod, Zeroable};

use crate::{Errno, Level, Protocol, Shutdown, SocketOption};

/// The sizes of a [`Config`](crate::Config).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "BsdInitConfig")]
pub struct LibraryConfig {
    pub version: u32,
    pub tcp_initial_send_size: u32,
    pub tcp_initial_receive_size: u32,
    pub tcp_max_send_size: u32,
    pub tcp_max_receive_size: u32,
    pub udp_send_size: u32,
    pub udp_receive_size: u32,
    pub efficiency: u32,
}

const _: () = assert!(size_of::<LibraryConfig>() == 0x20);

values!(
    LibraryConfig,
    Errno,
    Level,
    Protocol,
    Shutdown,
    SocketOption
);

interface! {
    /// The service. The number of the interface is not known.
    pub trait IClient(0) => BsdClient {
        /// Lends memory to the service and returns the number of the program.
        [0] fn register_client(
            &self,
            config: LibraryConfig,
            client: ClientProcessId,
            memory_size: u64,
            memory: CopyHandle,
        ) -> Result<u64>;
        /// Tells the service on another session to watch for the end of the program.
        [1] fn start_monitoring(&self, client: AppletResourceUserId) -> Result;
        [2] fn socket(&self, family: u32, kind: u32, protocol: Protocol) -> Result<(i32, Errno)>;
        [3] fn socket_exempt(&self, family: u32, kind: u32, protocol: Protocol)
            -> Result<(i32, Errno)>;
        [8] fn recv(&self, socket: i32, flags: i32, data: OutAutoSelectBuffer<'_>)
            -> Result<(i32, Errno)>;
        [9] fn recv_from(
            &self,
            socket: i32,
            flags: i32,
            data: OutAutoSelectBuffer<'_>,
            address: OutAutoSelectBuffer<'_>,
        ) -> Result<(i32, Errno, u32)>;
        [10] fn send(&self, socket: i32, flags: i32, data: InAutoSelectBuffer<'_>)
            -> Result<(i32, Errno)>;
        [11] fn send_to(
            &self,
            socket: i32,
            flags: i32,
            data: InAutoSelectBuffer<'_>,
            address: InAutoSelectBuffer<'_>,
        ) -> Result<(i32, Errno)>;
        [12] fn accept(&self, socket: i32, address: OutAutoSelectBuffer<'_>)
            -> Result<(i32, Errno, u32)>;
        [13] fn bind(&self, socket: i32, address: InAutoSelectBuffer<'_>) -> Result<(i32, Errno)>;
        [14] fn connect(&self, socket: i32, address: InAutoSelectBuffer<'_>)
            -> Result<(i32, Errno)>;
        [16] fn get_sock_name(&self, socket: i32, address: OutAutoSelectBuffer<'_>)
            -> Result<(i32, Errno, u32)>;
        [18] fn listen(&self, socket: i32, backlog: i32) -> Result<(i32, Errno)>;
        [21] fn set_sock_opt(
            &self,
            socket: i32,
            level: Level,
            option: SocketOption,
            value: InAutoSelectBuffer<'_>,
        ) -> Result<(i32, Errno)>;
        [22] fn shutdown(&self, socket: i32, how: Shutdown) -> Result<(i32, Errno)>;
        [26] fn close(&self, socket: i32) -> Result<(i32, Errno)>;
    }
}
