// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! The parts of emuMMC that do not touch hardware or foreign code.
//!
//! emuMMC runs inside of the file system process and answers its requests for
//! the eMMC from an image on the SD card. This crate has the
//! [configuration](Config), the [offsets](FsOffsets) of the hooks in each
//! version of that process, the [instructions](PatchPlan) that lead to them, and
//! the [`Image`], which finds the sectors for a request.
//!
//! A request that the image cannot answer is an error. Nothing here knows how
//! to reach the eMMC.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod config;
mod dma;
mod fatal;
mod image;
mod mount;
mod offsets;
mod patch;
mod patrol;
mod version;

pub use config::{Config, ConfigPaths, NintendoPaths, PATH_SIZE, Storage};
pub use dma::{DmaWindow, WINDOW_COUNT, find_bounce_space, find_window};
pub use fatal::{FatalReason, ReportBuffer};
pub use image::{
    BOOT_PARTITION_SECTORS, FileImage, Image, MAX_PARTS, OutOfRange, Partition, Run, Runs,
    TransferError,
};
pub use mount::{FILE_PATH_SIZE, ImageMemory, MAX_EXTENTS, MAX_FILES, MountError};
pub use offsets::{FsOffsets, PathReference};
pub use patch::{HookAddresses, MAX_PATCHES, NOP, Patch, PatchError, PatchPlan};
pub use version::FsVersion;
