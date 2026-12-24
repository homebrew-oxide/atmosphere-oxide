// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Definitions that every part of the system shares: the versions of the
//! release, the system and its file system process, and the crash report that
//! survives a reboot.

#![no_std]
#![forbid(unsafe_code)]

mod fatal_error;
mod fs_version;
mod target_firmware;
mod version;

pub use fatal_error::FatalErrorContext;
pub use fs_version::FsVersion;
pub use target_firmware::TargetFirmware;
pub use version::{GIT_REVISION, RELEASE_VERSION, SUPPORTED_HOS_VERSION, Version};
