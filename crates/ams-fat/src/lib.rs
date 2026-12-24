// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! FAT12, FAT16, FAT32 and exFAT file systems with long names.
//!
//! [`Volume::mount`] needs a [`BlockDevice`] and [`Buffers`] from the caller.
//! There is no allocation. Paths are UTF-8 with `/` or `\` between the parts,
//! start at the root and do not depend on the case of letters. Operations with
//! paths need about 4 KiB of stack.
//!
//! A damaged file system leads to [`Error::Corrupted`]. No content of the
//! device makes this crate panic or loop forever.
//!
//! Not supported are sectors that do not have 512 bytes, partition tables with
//! GUIDs, and more than the first file system of a device.
//!
//! ```
//! # use ams_fat::{BlockDevice, Buffers, OpenFlags, Result, Volume};
//! fn append<D: BlockDevice>(device: D, line: &str) -> Result<(), D::Error> {
//!     let mut buffers = Buffers::new();
//!     let mut volume = Volume::mount(device, &mut buffers)?;
//!     let mut file = volume.open("/logs/boot.txt", OpenFlags::WRITE | OpenFlags::APPEND)?;
//!     volume.write(&mut file, line.as_bytes())?;
//!     volume.close(file)?;
//!     volume.unmount()?;
//!     Ok(())
//! }
//! ```

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod cache;
mod case;
mod chain;
mod device;
mod directory;
mod error;
mod extent;
mod file;
mod layout;
mod name;
mod time;
mod volume;

pub use cache::Buffers;
pub use device::{BlockDevice, SECTOR_SIZE};
pub use directory::{Attributes, Dir, DirEntry, Metadata};
pub use error::{Error, Result};
pub use extent::{Extent, ExtentMap};
pub use file::{File, OpenFlags};
pub use layout::Format;
pub use name::{MAX_NAME_LEN, Name, code_page_char};
pub use time::Timestamp;
pub use volume::Volume;
