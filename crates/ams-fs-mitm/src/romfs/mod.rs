// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! RomFS images that are made of an original one and of files on the SD card.
//!
//! Only the tables of the new image are built, in a file on the SD card. The contents of files are
//! read from where they are. For every file that is not on the SD card, nothing stays in memory
//! after the build.

mod builder;
mod image;
mod records;
mod sort;
mod table;

pub use image::{LayeredRomFs, LooseFiles};
