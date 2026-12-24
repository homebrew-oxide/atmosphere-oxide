// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_cfg::REQUIRED_SERVICES;
use ams_ncm_types::SystemProgramId;
use ams_os::{expect_success, target_firmware};
use ams_results::Result;
use ams_settings::{SettingsItemKey, SettingsName, SystemSettings};
use ams_sf::TargetFirmware;
use ams_sm::{ServiceManager, ServiceName};
use ams_spl::{General, SocType, Spl};

use crate::{Launcher, is_usb_required_to_mount_sd_card, launch_built_in, launch_from_sd_card};

/// What [`launch_pre_sd_card_boot_programs_and_boot2`] needs besides the programs.
pub trait PreSdCardSystem {
    /// See [`ServiceManager::wait_service`].
    fn wait_service(&self, name: ServiceName) -> Result;

    /// See [`ServiceManager::wait_mitm`].
    fn wait_mitm(&self, name: ServiceName) -> Result;

    /// Returns when the program `settings` can answer requests.
    fn wait_settings(&self) -> Result;

    fn soc_type(&self) -> Result<SocType>;
}

impl PreSdCardSystem for ServiceManager {
    fn wait_service(&self, name: ServiceName) -> Result {
        Self::wait_service(self, name)
    }

    fn wait_mitm(&self, name: ServiceName) -> Result {
        Self::wait_mitm(self, name)
    }

    fn wait_settings(&self) -> Result {
        const NAME: SettingsName = SettingsName::new("boot");
        const KEY: SettingsItemKey = SettingsItemKey::new("force_maintenance");
        // The answer does not matter, but it needs the database.
        SystemSettings::open(self)?.read_item(&NAME, &KEY, &mut [0])?;
        Ok(())
    }

    fn soc_type(&self) -> Result<SocType> {
        Ok(Spl::<General>::open(self)?.soc_type())
    }
}

/// Starts the programs that the SD card needs, and then `boot2` from the SD card.
///
/// Only the process manager calls this. It aborts if a service has an error.
#[doc(alias = "LaunchPreSdCardBootProgramsAndBoot2")]
pub fn launch_pre_sd_card_boot_programs_and_boot2(
    launcher: &impl Launcher,
    system: &impl PreSdCardSystem,
) {
    let wait_mitm = |name| expect_success(system.wait_mitm(ServiceName::new(name)));

    // The extension of the file system server should see all programs.
    wait_mitm("fsp-srv");

    launch_built_in(launcher, SystemProgramId::PSC);
    // `bus` depends on `pcie`, and `pcv` on `settings`.
    launch_built_in(launcher, SystemProgramId::PCIE);
    launch_built_in(launcher, SystemProgramId::BUS);
    launch_built_in(launcher, SystemProgramId::SETTINGS);
    expect_success(system.wait_settings());
    launch_built_in(launcher, SystemProgramId::PCV);
    if is_usb_required_to_mount_sd_card() {
        launch_built_in(launcher, SystemProgramId::USB);
    }

    for name in REQUIRED_SERVICES {
        expect_success(system.wait_service(name));
    }

    wait_mitm("set:sys");
    if expect_success(system.soc_type()) == SocType::Erista {
        wait_mitm(match target_firmware() >= TargetFirmware::V2_0_0 {
            true => "bpc",
            false => "bpc:c",
        });
    }

    launch_from_sd_card(launcher, SystemProgramId::BOOT2);
}
