// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The files of a development computer.
//!
//! - [`Client`] has the connection. It opens [`OpenFile`]s and [`OpenDirectory`]s by paths of the
//!   computer.
//! - [`FileManager`] is the object of the service `file_io` for other programs.
//! - [`HostFileSystem`] is a directory of the computer as an [`ams_fs::FileSystem`].

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod cache;
mod client;
mod file_system;
mod objects;
mod protocol;
mod session;

pub use client::{Client, ClientMemory, DiskSpace, OpenDirectory, OpenFile, TimeStamps};
pub use file_system::HostFileSystem;
pub use objects::{FileManager, FileObjects, FileServer, MAX_SESSIONS, SERVICE_NAME};
