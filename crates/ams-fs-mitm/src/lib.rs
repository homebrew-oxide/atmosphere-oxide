// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The server between `fsp-srv` and its clients.
//!
//! [`MODULE`] changes what programs open:
//!
//! - Files on the SD card replace those in the [RomFS images](romfs) of programs and data.
//! - Nobody can damage the [partitions](storage) that the console needs to start.
//! - Games can have their save data on the SD card, and `ns` uses the folder of an emulated eMMC.
//! - The browser shows pages from the SD card.
//!
//! The program calls [`set_up`] first, and [`prepare_launch`] when the process manager starts another
//! program. Save data on the SD card need the buffer pool of `ams_fssystem`, which belongs to the whole
//! program.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod dynamic_heap;
mod file_systems;
#[allow(unsafe_code)]
pub mod heap;
mod layered;
mod module;
mod objects;
pub mod romfs;
mod service;
pub mod storage;

use core::fmt;

use ams_os::Mutex;

pub use layered::prepare_launch;
pub use module::MODULE;
pub use service::{FsMitmClient, IFsMitmInterface};

/// What the crate needs to know about the console and about the boot loader.
#[derive(Clone, Copy)]
pub struct Configuration {
    /// The key in the boot configurations of a boot loader that replaces the one of Nintendo.
    #[doc(alias = "CustomPublicKey")]
    pub custom_public_key: [u8; storage::PUBLIC_KEY_SIZE],
    /// Whether the boot ROM of the console has no bug that lets others start their programs.
    pub is_rcm_bug_patched: bool,
}

impl fmt::Debug for Configuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Configuration")
            .field("is_rcm_bug_patched", &self.is_rcm_bug_patched)
            .finish_non_exhaustive()
    }
}

static CONFIGURATION: Mutex<Option<Configuration>> = Mutex::new(None);

/// Sets the configuration, which has to happen before [`MODULE`] runs.
pub fn set_up(configuration: Configuration) {
    *CONFIGURATION.lock() = Some(configuration);
}

fn configuration() -> Configuration {
    CONFIGURATION.lock().expect("there is no configuration")
}
