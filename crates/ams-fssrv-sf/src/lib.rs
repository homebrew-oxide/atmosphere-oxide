// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Interfaces of the file system services.
//!
//! Servers implement the traits, and clients have the same methods. The types in the messages are
//! in [`ams_fs`].

#![no_std]
#![forbid(unsafe_code)]

mod device;
mod file_system;
mod file_system_proxy;
mod loader;
mod path;
mod storage;

use ams_sm::ServiceName;

pub use device::{DeviceOperatorClient, EventNotifierClient, IDeviceOperator, IEventNotifier};
pub use file_system::{
    DirectoryClient, FileClient, FileSystemClient, IDirectory, IFile, IFileSystem,
};
pub use file_system_proxy::{FileSystemProxyClient, IFileSystemProxy};
pub use loader::{
    FileSystemProxyForLoaderClient, IFileSystemProxyForLoader, IProgramRegistry,
    ProgramRegistryClient,
};
pub use path::Path;
pub use storage::{IStorage, IStorageForBatchRead, StorageClient, StorageForBatchReadClient};

/// The name of [`IFileSystemProxy`].
#[doc(alias = "FileSystemProxyServiceName")]
pub const FILE_SYSTEM_PROXY_SERVICE_NAME: ServiceName = ServiceName::new("fsp-srv");

/// The name of [`IProgramRegistry`].
#[doc(alias = "ProgramRegistryServiceName")]
pub const PROGRAM_REGISTRY_SERVICE_NAME: ServiceName = ServiceName::new("fsp-pr");

/// The name of [`IFileSystemProxyForLoader`].
#[doc(alias = "FileSystemProxyForLoaderServiceName")]
pub const FILE_SYSTEM_PROXY_FOR_LOADER_SERVICE_NAME: ServiceName = ServiceName::new("fsp-ldr");
