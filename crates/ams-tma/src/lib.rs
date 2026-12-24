// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Interfaces of the services that reach a development computer.
//!
//! | Service | Interface | What it does |
//! | --- | --- | --- |
//! | `htcs` | [`IHtcsManager`] | Sockets to programs on the computer |
//! | `file_io` | [`IFileManager`], [`IDeprecatedFileManager`] before 6.0.0 | Files of the computer |
//! | `htc` | [`IHtcManager`] | Variables, commands and the state of the connection |
//!
//! Servers implement the traits, and clients have the same methods.

#![no_std]
#![forbid(unsafe_code)]

mod file;
mod htc;
mod htcs;
mod socket;

pub use file::{
    DeprecatedFileManagerClient, DirectoryAccessorClient, FileAccessorClient, FileManagerClient,
    IDeprecatedFileManager, IDirectoryAccessor, IFileAccessor, IFileManager, Path,
};
pub use htc::{HtcManagerClient, IHtcManager};
pub use htcs::{HtcsManagerClient, IHtcsManager, ISocket, SocketClient};
pub use socket::{
    FcntlCommand, MessageFlags, NAME_SIZE, Name, SESSION_COUNT_MAX, SOCKET_COUNT_MAX, ShutdownType,
    SocketAddress, SocketError, StatusFlags,
};
