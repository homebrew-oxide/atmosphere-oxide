// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The version of the system, with the one of Atmosphere for the home menu.

use ams_fs::{FileSystem, OpenMode, Path, RomFsFileSystem};
use ams_mitm_core::{Console, console};
use ams_ncm_types::{SystemAppletId, SystemDataId};
use ams_os::{Mutex, expect_success};
use ams_results::Result;
use ams_settings::FirmwareVersion;
use ams_util::format_to;
use bytemuck::Zeroable;

#[derive(Clone, Copy)]
struct Versions {
    system: FirmwareVersion,
    atmosphere: FirmwareVersion,
}

/// Reads the version from the data of the system.
fn read(console: &dyn Console) -> Result<FirmwareVersion> {
    let image = RomFsFileSystem::new(console.open_system_data(SystemDataId::SYSTEM_VERSION)?)?;
    let file = image.open_file(Path::from_static("/file"), OpenMode::READ)?;
    let mut version = FirmwareVersion::zeroed();
    file.read_exact(0, bytemuck::bytes_of_mut(&mut version))?;
    Ok(version)
}

impl Versions {
    fn load(console: &dyn Console) -> Result<Self> {
        let system = read(console)?;
        let mut atmosphere = system;
        let release = console.atmosphere_version();
        let storage = match console.emummc() {
            Some(_) => 'E',
            None => 'S',
        };
        let text = system.display_version();
        let room = &mut atmosphere.display_version[text.len()..];
        // With two digits in every number it is just short enough.
        format_to(
            room,
            format_args!(
                "|AMS {}.{}.{}|{storage}",
                release.major, release.minor, release.micro
            ),
        );
        Ok(Self { system, atmosphere })
    }
}

/// Returns the version for a program. The home menu and the menu for maintenance show it to the
/// user, and everybody else needs the text of the system.
#[doc(alias("GetFirmwareVersionImpl", "CacheFirmwareVersion"))]
pub(crate) fn version_for(program_id: u64) -> FirmwareVersion {
    static VERSIONS: Mutex<Option<Versions>> = Mutex::new(None);
    let mut versions = VERSIONS.lock();
    let versions = versions.get_or_insert_with(|| expect_success(Versions::load(console())));
    let menus = [SystemAppletId::QLAUNCH, SystemAppletId::MAINTENANCE_MENU];
    match menus.iter().any(|menu| menu.0 == program_id) {
        true => versions.atmosphere,
        false => versions.system,
    }
}
