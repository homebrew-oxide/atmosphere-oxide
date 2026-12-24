// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The exact version of the system.
//!
//! The boot loader only knows an approximation. All programs that need the exact version wait at
//! their start until this one has set it.

use ams_common::TargetFirmware;
use ams_fs::{FileSystem, OpenMode, Path, RomFsFileSystem, try_arc};
use ams_fs_client::open_data_storage;
use ams_ncm_types::{StorageId, SystemDataId};
use ams_results::{Result, fs};
use ams_settings::FirmwareVersion;
use ams_smc::ConfigItem;
use ams_spl::{General, Spl};
use bytemuck::Zeroable;

/// Opens data that are a part of the system.
pub fn open_system_data(id: SystemDataId) -> Result<RomFsFileSystem> {
    let image = open_data_storage(id.into(), StorageId::BUILT_IN_SYSTEM)?;
    RomFsFileSystem::new(try_arc(image, fs::ALLOCATION_MEMORY_FAILED_IN_DATA_A)?)
}

#[doc(alias = "GetSettingsFirmwareVersion")]
fn installed_version() -> Result<TargetFirmware> {
    let files = open_system_data(SystemDataId::SYSTEM_VERSION)?;
    let file = files.open_file(Path::from_static("/file"), OpenMode::READ)?;
    let mut version = FirmwareVersion::zeroed();
    file.read_exact(0, bytemuck::bytes_of_mut(&mut version))?;
    let FirmwareVersion {
        major,
        minor,
        micro,
        ..
    } = version;
    Ok(TargetFirmware::new(major, minor, micro))
}

/// Reads the version of the installed system and tells it to the secure monitor.
///
/// This goes through the service, because its program also has to know the exact version. The
/// caller still has the approximation and has to ask the secure monitor again.
#[doc(alias = "SetNonApproximateVersionInternal")]
pub fn set_exact_version(spl: &Spl<General>) -> Result {
    let version = installed_version()?;
    spl.set_config(ConfigItem::EXOSPHERE_API_VERSION, version.raw().into())
}
