// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Data that the boot stages and the secure monitor hand to each other.
//!
//! This has the layouts of the boot configuration, of package 2 and of the
//! configuration of the secure monitor, the memory map, and the format of the
//! page tables. It accesses no hardware.
//!
//! The keys in [`VolatileKeys`] are not part of this project. The program that
//! needs them gets them as an input of its build.

#![no_std]
#![forbid(unsafe_code)]

mod boot_config;
mod bootloader;
mod configuration;
mod context;
mod emummc;
mod error_info;
pub mod key_generation;
pub mod key_slots;
pub mod layout;
mod package2;
pub mod page_table;
mod sdram;

pub use boot_config::{
    BootConfig, BootConfigData, BootConfigSignedData, MemoryArrange, MemoryMode, MemorySize,
};
pub use bootloader::{
    BctParameters, BootloaderAttributes, BootloaderState, SecureMonitorParameters,
    SecureMonitorState,
};
pub use configuration::{
    ConfigurationFlags, DEFAULT_LOG_BAUD_RATE, SecureMonitorConfiguration,
    SecureMonitorStorageConfiguration,
};
pub use context::{ConfigurationContext, VolatileData, VolatileKeys, stack};
pub use emummc::{EmummcBaseConfiguration, EmummcConfiguration, EmummcPath, EmummcStorage};
pub use error_info::{ErrorColor, ErrorInfo, ErrorReason, PMC_ERROR_SCRATCH_OFFSET};
pub use package2::{
    BOOTLOADER_VERSION, PACKAGE2_SIZE_MAX, PAYLOAD_ALIGNMENT, PAYLOAD_COUNT, Package2Header,
    Package2Meta,
};
pub use sdram::{EristaSdramParams, MarikoSdramParams, MemoryType};
