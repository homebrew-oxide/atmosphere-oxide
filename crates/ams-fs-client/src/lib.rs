// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Files and file systems of the file system service.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod remote;
mod session;

pub use remote::{
    RemoteDirectory, RemoteEventNotifier, RemoteFile, RemoteFileSystem, RemoteStorage,
    RemoteStorageForBatchRead,
};
pub use session::{
    ServiceObject, file_system_proxy, file_system_proxy_for_loader, initialize_for_system,
    initialize_loader_with_session, initialize_with_multi_session_for_system,
    initialize_with_session, open_program_registry,
};
