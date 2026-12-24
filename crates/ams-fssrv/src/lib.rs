// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The server for file systems, and what programs may do with it.
//!
//! - [`access_control`] and [`ProgramRegistry`] tell which program may use what.
//! - [`FileSystemProxy`] and [`server`] are the services.
//! - [`initialize_library`] prepares a program that opens content archives itself, and the
//!   `create_*` functions open other images.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod access_control;
mod creators;
mod external_key;
mod library;
mod program_index_map;
mod program_registry;
mod proxy;
pub mod server;

pub use creators::{
    StorageOnNcaCreator, create_partition_file_system, create_rom_file_system,
    create_sub_directory_file_system,
};
pub use external_key::ExternalKeyManager;
pub use library::initialize_library;
pub use program_index_map::ProgramIndexMap;
pub use program_registry::{
    InvalidProgramRegistryService, ProgramInfo, ProgramRegistry, ProgramRegistryService,
};
pub use proxy::{FileSystemProxy, HostFileSystemCreator, InvalidFileSystemProxyForLoader};
