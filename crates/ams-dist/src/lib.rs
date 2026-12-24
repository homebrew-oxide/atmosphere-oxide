// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The build of the whole release: the homebrew applications, the boot images,
//! `package3` and the archives. [`keys`] prepares an input of the build. The
//! formats of the other programs are in `ams-pack`.
//!
//! The formats work on byte slices. Only [`dist`], [`release`] and the command
//! line program touch files.
//!
//! It is empty in builds for the console, which have no `std`.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![cfg(not(any(target_os = "horizon", target_os = "none")))]
#![forbid(unsafe_code)]

pub mod dist;
pub mod image;
pub mod keys;
pub mod nro;
pub mod package3;
pub mod regions;
pub mod release;
pub mod splash;
pub mod zip;
