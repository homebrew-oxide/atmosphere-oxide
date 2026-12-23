// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Reports about crashes of the system, and the reboot after an error.

use ams_common::FatalErrorContext;
use ams_exo_soc::fuse::SocType;
use ams_exo_soc::pmic::Pmic;
use ams_fat::{BlockDevice, OpenFlags};
use ams_fusee_core::package3::Package3;
use ams_reg::Registers;
use ams_results::fs;
use ams_tegra::pmc;
use ams_util::Timer;

use crate::FileError;
use crate::card::{Card, Path};
use crate::platform::{Devices, Platform};

/// Where the secure monitor leaves a report.
pub const REPORT: usize = 0x4003_E000;

/// Where the program that runs right after the reboot has to be, and the boot
/// loader that it starts.
pub const REBOOT_STUB: usize = 0x4003_F000;
pub const REBOOT_PAYLOAD: usize = 0x4001_0000;

#[doc(alias = "SaveFatalErrorContext")]
pub fn save_report<D>(card: &mut Card<'_, D>, report: &FatalErrorContext) -> ams_results::Result
where
    D: BlockDevice<Error = ams_results::Error>,
{
    let path = Path::<0x40>::new(format_args!(
        "/atmosphere/fatal_errors/report_{:016x}.bin",
        report.report_identifier
    ));
    let path = path.expect("the path has a fixed length");
    card.save(
        path.as_str(),
        bytemuck::bytes_of(report),
        OpenFlags::CREATE_NEW,
    )
    .map_err(|error| match error {
        FileError::Device(error) => error,
        FileError::FileNotFound | FileError::PathNotFound => fs::PATH_NOT_FOUND,
        FileError::InvalidName => fs::INVALID_PATH.into(),
        FileError::AlreadyExists => fs::PATH_ALREADY_EXISTS,
        FileError::AccessDenied | FileError::NoSpace => fs::PERMISSION_DENIED.into(),
        _ => fs::PRECONDITION_VIOLATION.into(),
    })
}

#[doc(alias = "WaitForReboot")]
pub fn wait_for_power_button<P: Platform>(devices: &Devices<P>) {
    let power = Pmic::new(&devices.i2c5);
    while !power.is_power_button_pressed() {
        devices.timer.wait_us(100);
    }
}

/// Prepares a reboot that starts the boot loader again, and returns whether that
/// is possible.
///
/// The boot ROM of Erista restores the memory settings when the console wakes
/// up. With these values it calls the program at [`REBOOT_STUB`] instead.
#[doc(alias = "RebootToSelf")]
pub fn prepare_reboot_to_self<P: Platform>(devices: &Devices<P>, package: &Package3<'_>) -> bool {
    if devices.fuses.soc_type() != SocType::Erista || !package.is_valid() {
        return false;
    }
    // The second write of the settings becomes one of an instruction, which
    // makes a supervisor call.
    devices.power.write(pmc::SCRATCH45, 0x2E38_DFFF);
    devices.power.write(pmc::SCRATCH46, 0x6001_DC28);
    // Another write sets the handler of these calls.
    devices.power.write(pmc::SCRATCH33, REBOOT_STUB as u32);
    devices.power.write(pmc::SCRATCH40, 0x6000_F208);
    // The console counts as asleep.
    devices.power.write(pmc::SCRATCH0, 1);
    true
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;
    use crate::testing::{Model, TestCard, TestPlatform};

    #[test]
    fn saves_reports_once() {
        let report = FatalErrorContext {
            magic: FatalErrorContext::MAGIC,
            report_identifier: 0x12AB,
            ..Zeroable::zeroed()
        };
        let (_, result) = TestCard::new(&[]).with(|card| save_report(card, &report));
        assert_eq!(result, Err(fs::PATH_NOT_FOUND));

        let card = TestCard::new(&[("/atmosphere/fatal_errors/old", &[])]);
        card.with(|card| {
            assert_eq!(save_report(card, &report), Ok(()));
            assert_eq!(save_report(card, &report), Err(fs::PATH_ALREADY_EXISTS));
            let mut buffer = [0; 0x1000];
            let path = "/atmosphere/fatal_errors/report_00000000000012ab.bin";
            let file = card.read_file(path, &mut buffer, "").unwrap();
            assert_eq!(file.unwrap(), bytemuck::bytes_of(&report));
        });
    }

    #[test]
    fn only_erista_can_start_this_program_again() {
        let mut data = vec![0; ams_fusee_core::package3::SIZE];
        for (model, magic, writes) in [
            (Model::Icosa, b"PK31", 5),
            (Model::Icosa, b"PK32", 0),
            (Model::Iowa, b"PK31", 0),
        ] {
            data[..4].copy_from_slice(magic);
            let platform = TestPlatform::new(model);
            let package = Package3::new(data.as_array().unwrap());
            let is_ready = prepare_reboot_to_self(&platform.devices(), &package);
            assert_eq!(is_ready, writes > 0);
            assert_eq!(platform.bus.take_writes().len(), writes);
        }
    }
}
