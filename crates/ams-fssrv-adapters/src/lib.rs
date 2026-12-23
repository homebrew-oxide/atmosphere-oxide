// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Lets clients of a service use the storages and file systems of [`ams_fs`].
//!
//! The adapters check what clients send before anything below sees it. The memory of clients can
//! change at any time, so the data go through buffers on the heap. A transfer of more than
//! 256 KiB takes several reads or writes of the storage or file below.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod file_system;
mod storage;
mod transfer;

pub use file_system::{
    DirectoryInterfaceAdapter, FileInterfaceAdapter, FileSystemInterfaceAdapter,
    FileSystemObjectFactory, FileSystemObjectPools,
};
pub use storage::{StorageInterfaceAdapter, StorageInterfaceAdapterForBatchRead};
