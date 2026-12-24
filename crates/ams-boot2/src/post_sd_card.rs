// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_cfg::{SdCard, SdCardAccess};
use ams_dd::DeviceCode;
use ams_fs::{DirectoryEntry, OpenDirectoryMode, OpenMode, Path, PathBuf, ReadOption};
use ams_gpio::device_code::{BUTTON_VOL_DN, BUTTON_VOL_UP};
use ams_ncm_types::{AtmosphereProgramId, ProgramId, SystemProgramId};
use ams_os::{abort_with, expect_success, target_firmware};
use ams_results::Result;
use ams_settings::{SettingsItemKey, SettingsName};
use ams_sf::TargetFirmware;
use ams_sm::ServiceName;

use crate::{Launcher, is_usb_required_to_mount_sd_card, launch_built_in, launch_from_sd_card};

/// What [`launch_post_sd_card_boot_programs`] needs besides the programs and the SD card.
pub trait PostSdCardSystem {
    /// Lets programs use the contents in the memory for the system.
    fn activate_system_content_storage(&self) -> Result;

    /// See [`SystemSettings::read_item`](ams_settings::SystemSettings::read_item).
    fn read_setting(
        &self,
        name: &SettingsName,
        key: &SettingsItemKey,
        value: &mut [u8],
    ) -> Result<usize>;

    /// Returns whether the pad of a button is low, and `false` if it is not there.
    #[doc(alias = "GetGpioPadLow")]
    fn is_button_pressed(&self, button: DeviceCode) -> bool;

    fn set_maintenance_boot(&self) -> Result;

    /// See [`ServiceManager::declare_future_mitm`](ams_sm::ServiceManager::declare_future_mitm).
    fn declare_future_mitm(&self, name: ServiceName) -> Result;

    fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool>;
}

/// The programs in their order. `ECLCT` and `LOG_MANAGER` are missing on purpose.
#[doc(alias = "AdditionalLaunchPrograms")]
const PROGRAMS: [SystemProgramId; 40] = [
    SystemProgramId::OMM,
    SystemProgramId::AM,
    SystemProgramId::NV_SERVICES,
    SystemProgramId::NVN_FLINGER,
    SystemProgramId::VI,
    SystemProgramId::PGL,
    SystemProgramId::NS,
    SystemProgramId::PPC,
    SystemProgramId::PTM,
    SystemProgramId::HID,
    SystemProgramId::AUDIO,
    SystemProgramId::LBL,
    SystemProgramId::WLAN,
    SystemProgramId::BLUETOOTH,
    SystemProgramId::BSD_SOCKETS,
    SystemProgramId::ETH,
    SystemProgramId::NIFM,
    SystemProgramId::LDN,
    SystemProgramId::ACCOUNT,
    SystemProgramId::FRIENDS,
    SystemProgramId::NFC,
    SystemProgramId::JPEG_DEC,
    SystemProgramId::CAP_SRV,
    SystemProgramId::SSL,
    SystemProgramId::NIM,
    SystemProgramId::BCAT,
    SystemProgramId::ERPT,
    SystemProgramId::ES,
    SystemProgramId::PCTL,
    SystemProgramId::BTM,
    SystemProgramId::EUPLD,
    SystemProgramId::GLUE,
    SystemProgramId::NPNS,
    SystemProgramId::FATAL,
    SystemProgramId::RO,
    SystemProgramId::PROFILER,
    SystemProgramId::SDB,
    SystemProgramId::OLSC,
    SystemProgramId::NGC,
    SystemProgramId::NGCT,
];

/// The programs that do not start with the others in maintenance mode.
#[doc(alias = "AdditionalMaintenanceLaunchPrograms")]
const NOT_IN_MAINTENANCE: [SystemProgramId; 4] = [
    SystemProgramId::FRIENDS,
    SystemProgramId::BCAT,
    SystemProgramId::EUPLD,
    SystemProgramId::NPNS,
];

fn is_enabled(system: &impl PostSdCardSystem, name: &str, key: &str) -> bool {
    let mut value = [0];
    let (name, key) = (SettingsName::new(name), SettingsItemKey::new(key));
    expect_success(system.read_setting(&name, &key, &mut value));
    value != [0]
}

fn is_atmosphere_setting_enabled(system: &impl PostSdCardSystem, key: &str) -> bool {
    is_enabled(system, "atmosphere", key)
}

fn is_maintenance_mode(system: &impl PostSdCardSystem) -> bool {
    is_enabled(system, "boot", "force_maintenance")
        || system.is_button_pressed(BUTTON_VOL_UP) && system.is_button_pressed(BUTTON_VOL_DN)
}

fn parse_program_id(name: &[u8]) -> Option<ProgramId> {
    if name.len() != 16 || !name.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let digits = str::from_utf8(name).ok()?;
    u64::from_str_radix(digits, 16).ok().map(ProgramId)
}

/// Calls `f` for the programs on the SD card that have the flag to start with the console.
#[doc(alias = "IterateOverFlaggedProgramsOnSdCard")]
fn for_each_flagged_program<A: SdCardAccess>(sd_card: &SdCard<A>, mut f: impl FnMut(ProgramId)) {
    let contents = Path::from_static("/atmosphere/contents");
    let Ok(contents) = sd_card
        .wait_initialized()
        .open_directory(contents, OpenDirectoryMode::DIRECTORY)
    else {
        return;
    };

    let mut entry = [DirectoryEntry::default()];
    while contents.read(&mut entry) == Ok(1) {
        if let Some(program_id) = parse_program_id(entry[0].name())
            && sd_card.has_content_specific_flag(program_id, "boot2")
        {
            f(program_id);
        }
    }
}

/// Lets clients of a service wait if a program on the SD card will get between them.
///
/// The program lists the names of these services in a file, one on each line.
#[doc(alias = "DetectAndDeclareFutureMitms")]
fn declare_future_mitms<A: SdCardAccess>(system: &impl PostSdCardSystem, sd_card: &SdCard<A>) {
    for_each_flagged_program(sd_card, |program_id| {
        let path = format_args!("/atmosphere/contents/{program_id}/mitm.lst");
        let file = PathBuf::fixed(path).and_then(|path| {
            sd_card
                .wait_initialized()
                .open_file(path.as_path(), OpenMode::READ)
        });
        let Ok(file) = file else {
            return;
        };

        let mut list = [0; 0x400];
        let size = expect_success(file.read(0, &mut list, ReadOption::empty()));
        let names = list[..size].split(|byte| matches!(byte, b'\r' | b'\n'));
        for name in names.filter(|name| !name.is_empty()) {
            let mut encoded = ServiceName::INVALID;
            let Some(bytes) = encoded.0.get_mut(..name.len()) else {
                abort_with(ams_results::sm::INVALID_SERVICE_NAME);
            };
            bytes.copy_from_slice(name);
            expect_success(system.declare_future_mitm(encoded));
        }
    });
}

/// Starts all programs that can wait until the SD card is ready.
///
/// Only the program `boot2` calls this. It aborts if a service has an error.
#[doc(alias = "LaunchPostSdCardBootPrograms")]
pub fn launch_post_sd_card_boot_programs<A: SdCardAccess>(
    launcher: &impl Launcher,
    system: &impl PostSdCardSystem,
    sd_card: &SdCard<A>,
) {
    let launch_built_in = |program_id| launch_built_in(launcher, program_id);

    if !is_usb_required_to_mount_sd_card() {
        launch_built_in(SystemProgramId::USB);
    }

    expect_success(system.activate_system_content_storage());

    let is_maintenance_mode = is_maintenance_mode(system);
    if is_maintenance_mode {
        expect_success(system.set_maintenance_boot());
    }

    declare_future_mitms(system, sd_card);

    let is_htc_enabled = is_atmosphere_setting_enabled(system, "enable_htc");
    if is_htc_enabled {
        launch_from_sd_card(launcher, SystemProgramId::HTC);
        launch_from_sd_card(launcher, SystemProgramId::CS);
        launch_from_sd_card(launcher, SystemProgramId::DMNT_GEN2);
    } else {
        let is_gdb_stub_enabled =
            is_atmosphere_setting_enabled(system, "enable_standalone_gdbstub");
        let debugger = match is_gdb_stub_enabled {
            true => SystemProgramId::DMNT_GEN2,
            false => SystemProgramId::DMNT,
        };
        launch_from_sd_card(launcher, debugger);
        launch_built_in(SystemProgramId::TMA);
    }

    if is_htc_enabled || is_atmosphere_setting_enabled(system, "enable_log_manager") {
        launch_from_sd_card(launcher, AtmosphereProgramId::ATMOSPHERE_LOG_MANAGER);
    } else {
        launch_built_in(SystemProgramId::LOG_MANAGER);
    }

    PROGRAMS
        .into_iter()
        .filter(|program_id| !is_maintenance_mode || !NOT_IN_MAINTENANCE.contains(program_id))
        .for_each(launch_built_in);
    if is_maintenance_mode && target_firmware() >= TargetFirmware::V7_0_0 {
        launch_built_in(SystemProgramId::NPNS);
    }
    if target_firmware() < TargetFirmware::V12_0_0 {
        launch_built_in(SystemProgramId::GRC);
        launch_built_in(SystemProgramId::MIGRATION);
    }

    launch_from_sd_card(launcher, AtmosphereProgramId::ATMOSPHERE_MEMLET);

    for_each_flagged_program(sd_card, |program_id| {
        if !expect_success(system.has_launched_boot_program(program_id)) {
            launch_from_sd_card(launcher, program_id);
        }
    });
}
