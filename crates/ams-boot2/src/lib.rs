// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The order in which the programs of the system start.
//!
//! The kernel only starts the most important programs. The process manager calls
//! [`launch_pre_sd_card_boot_programs_and_boot2`], which starts what the SD card needs and then the
//! program `boot2` from the card. That one calls [`launch_post_sd_card_boot_programs`] for the rest.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod post_sd_card;
mod pre_sd_card;
#[cfg(test)]
mod tests;

pub use post_sd_card::{PostSdCardSystem, launch_post_sd_card_boot_programs};
pub use pre_sd_card::{PreSdCardSystem, launch_pre_sd_card_boot_programs_and_boot2};

use ams_ncm_types::{ProgramId, ProgramLocation, StorageId, SystemProgramId};
use ams_os::{abort_with, target_firmware};
use ams_pm::LaunchFlags;
use ams_results::{Result, svc};
use ams_sf::TargetFirmware;

/// Starts programs.
///
/// The process manager does this without a service, and all others are its clients.
pub trait Launcher {
    /// See [`Shell::launch_program`](ams_pm::Shell::launch_program).
    fn launch_program(&self, location: ProgramLocation, flags: LaunchFlags) -> Result<u64>;
}

impl Launcher for ams_pm::Shell {
    fn launch_program(&self, location: ProgramLocation, flags: LaunchFlags) -> Result<u64> {
        Self::launch_program(self, location, flags)
    }
}

/// Not every program is there on every console, so most errors do not matter.
#[doc(alias = "LaunchProgram")]
fn launch(launcher: &impl Launcher, program_id: impl Into<ProgramId>, storage_id: StorageId) {
    let program_id = program_id.into();
    if program_id == SystemProgramId::PGL.into() && target_firmware() < TargetFirmware::V10_0_0 {
        return;
    }
    let location = ProgramLocation::new(program_id, storage_id);
    if let Err(error) = launcher.launch_program(location, LaunchFlags::empty())
        && [svc::OUT_OF_RESOURCE, svc::OUT_OF_MEMORY, svc::LIMIT_REACHED].contains(&error)
    {
        abort_with(error);
    }
}

fn launch_built_in(launcher: &impl Launcher, program_id: SystemProgramId) {
    launch(launcher, program_id, StorageId::BUILT_IN_SYSTEM);
}

/// Starts a program that is on the SD card.
fn launch_from_sd_card(launcher: &impl Launcher, program_id: impl Into<ProgramId>) {
    launch(launcher, program_id, StorageId::NONE);
}

/// The file system server needs the USB driver before it can use the SD card on newer systems.
fn is_usb_required_to_mount_sd_card() -> bool {
    target_firmware() >= TargetFirmware::V9_0_0
}
