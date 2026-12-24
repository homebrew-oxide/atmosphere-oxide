// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::{Path, ensure_directory, try_box};
use ams_fs_client::{RemoteFileSystem, ServiceObject, check_mount_name, open_sd_card, register};
use ams_fssystem_fs::SubDirectoryFileSystem;
use ams_results::{Result, fs};

#[doc(alias = "AtmosphereErrorReportDirectory")]
const DIRECTORY: Path<'static> = Path::from_static("/atmosphere/erpt_reports");

/// Opens the directory for error reports on the SD card, and creates it if it is not there.
pub fn open_sd_card_error_report_directory()
-> Result<SubDirectoryFileSystem<RemoteFileSystem<ServiceObject>>> {
    let sd_card = open_sd_card()?;
    ensure_directory(&sd_card, DIRECTORY)?;
    SubDirectoryFileSystem::new(sd_card, DIRECTORY)
}

/// Mounts the directory of [`open_sd_card_error_report_directory`].
pub fn mount_sd_card_error_report_directory_for_atmosphere(name: &str) -> Result {
    check_mount_name(name)?;
    let directory = open_sd_card_error_report_directory()?;
    let error = fs::ALLOCATION_MEMORY_FAILED_IN_SD_CARD_A;
    register(name, try_box(directory, error)?, None)
}
