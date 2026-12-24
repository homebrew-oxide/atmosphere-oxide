// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::format;
use std::string::{String, ToString};
use std::sync::{Arc, Mutex, MutexGuard};
use std::vec::Vec;

use ams_cfg::{SdCard, SdCardAccess};
use ams_dd::DeviceCode;
use ams_fs::FileSystem;
use ams_fs_mock::MockFileSystem;
use ams_gpio::device_code::{BUTTON_VOL_DN, BUTTON_VOL_UP};
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::set_target_firmware;
use ams_pm::LaunchFlags;
use ams_results::{Error, Result, ncm, svc};
use ams_settings::{SettingsItemKey, SettingsName};
use ams_sf::TargetFirmware;
use ams_sm::ServiceName;
use ams_spl::SocType;

use crate::{
    Launcher, PostSdCardSystem, PreSdCardSystem, launch_post_sd_card_boot_programs,
    launch_pre_sd_card_boot_programs_and_boot2,
};

/// The version of the system is the same for all threads.
static FIRMWARE: Mutex<()> = Mutex::new(());

fn use_firmware(version: TargetFirmware) -> MutexGuard<'static, ()> {
    let guard = FIRMWARE.lock().unwrap_or_else(|error| error.into_inner());
    set_target_firmware(version);
    guard
}

/// Writes down everything that happens.
#[derive(Default)]
struct Console {
    log: Mutex<Vec<String>>,
    launch_error: Option<Error>,
    is_mariko: bool,
    enabled_settings: Vec<&'static str>,
    pressed: Vec<DeviceCode>,
    launched: Vec<ProgramId>,
    files: MockFileSystem,
}

impl Console {
    fn log(&self, entry: String) {
        self.log.lock().unwrap().push(entry);
    }

    fn take_log(&self) -> Vec<String> {
        core::mem::take(&mut self.log.lock().unwrap())
    }

    fn start(&self) -> Vec<String> {
        launch_post_sd_card_boot_programs(self, self, &SdCard::new(Card(self.files.clone())));
        self.take_log()
    }
}

impl Launcher for Console {
    fn launch_program(&self, location: ProgramLocation, flags: LaunchFlags) -> Result<u64> {
        assert_eq!(flags, LaunchFlags::empty());
        let place = match location.storage_id {
            StorageId::NONE => "card",
            StorageId::BUILT_IN_SYSTEM => "nand",
            _ => panic!("a wrong storage"),
        };
        self.log(format!("{:X} {place}", location.program_id.0 & 0xFFFF_FFFF));
        self.launch_error.map_or(Ok(0x80), Err)
    }
}

impl PreSdCardSystem for Console {
    fn wait_service(&self, name: ServiceName) -> Result {
        self.log(format!("service {name:?}"));
        Ok(())
    }

    fn wait_mitm(&self, name: ServiceName) -> Result {
        self.log(format!("mitm {name:?}"));
        Ok(())
    }

    fn wait_settings(&self) -> Result {
        self.log("settings".to_string());
        Ok(())
    }

    fn soc_type(&self) -> Result<SocType> {
        Ok(match self.is_mariko {
            true => SocType::Mariko,
            false => SocType::Erista,
        })
    }
}

impl PostSdCardSystem for Console {
    fn activate_system_content_storage(&self) -> Result {
        self.log("activate".to_string());
        Ok(())
    }

    fn read_setting(
        &self,
        name: &SettingsName,
        key: &SettingsItemKey,
        value: &mut [u8],
    ) -> Result<usize> {
        let mut enabled = self.enabled_settings.iter();
        value[0] = enabled.any(|enabled| {
            let (enabled_name, enabled_key) = enabled.split_once('!').unwrap();
            (name, key)
                == (
                    &SettingsName::new(enabled_name),
                    &SettingsItemKey::new(enabled_key),
                )
        }) as u8;
        Ok(1)
    }

    fn is_button_pressed(&self, button: DeviceCode) -> bool {
        self.pressed.contains(&button)
    }

    fn set_maintenance_boot(&self) -> Result {
        self.log("maintenance".to_string());
        Ok(())
    }

    fn declare_future_mitm(&self, name: ServiceName) -> Result {
        self.log(format!("declare {name:?}"));
        Ok(())
    }

    fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        Ok(self.launched.contains(&program_id))
    }
}

struct Card(MockFileSystem);

impl SdCardAccess for Card {
    fn has_service(&self, _name: ServiceName) -> Result<bool> {
        Ok(true)
    }

    fn wait_service(&self, _name: ServiceName) -> Result {
        Ok(())
    }

    fn open_sd_card(&self) -> Result<Arc<dyn FileSystem>> {
        Ok(Arc::new(self.0.clone()))
    }
}

/// The last digits of the programs that start in every mode, in the order of the original.
const COMMON: [&str; 36] = [
    "45", "23", "19", "1C", "2D", "42", "1F", "1B", "10", "13", "14", "29", "16", "B", "12", "46",
    "F", "18", "1E", "20", "3C", "22", "24", "25", "2B", "33", "2E", "2A", "31", "34", "37", "38",
    "39", "3E", "50", "41",
];

fn from_nand(digits: &str) -> String {
    format!("{digits} nand")
}

fn contains(log: &[String], entry: &str) -> bool {
    log.iter().any(|other| other == entry)
}

/// Puts entries behind a program.
fn insert_after(programs: &mut Vec<String>, digits: &str, entry: &str) {
    let position = programs
        .iter()
        .position(|program| *program == from_nand(digits));
    programs.insert(position.unwrap() + 1, from_nand(entry));
}

fn common_programs() -> Vec<String> {
    COMMON.into_iter().map(from_nand).collect()
}

fn normal_programs() -> Vec<String> {
    let mut programs = common_programs();
    insert_after(&mut programs, "1E", "E");
    insert_after(&mut programs, "25", "C");
    insert_after(&mut programs, "2A", "30");
    insert_after(&mut programs, "31", "2F");
    programs
}

#[test]
fn starts_what_the_sd_card_needs() {
    let _firmware = use_firmware(TargetFirmware::V9_0_0);
    let mut console = Console::default();
    launch_pre_sd_card_boot_programs_and_boot2(&console, &console);
    let expected = [
        "mitm \"fsp-srv\"",
        "21 nand",
        "1D nand",
        "A nand",
        "9 nand",
        "settings",
        "1A nand",
        "6 nand",
        "service \"pcv\"",
        "service \"gpio\"",
        "service \"pinmux\"",
        "service \"psc:m\"",
        "mitm \"set:sys\"",
        "mitm \"bpc\"",
        "8 card",
    ];
    assert_eq!(console.take_log(), expected);

    console.is_mariko = true;
    launch_pre_sd_card_boot_programs_and_boot2(&console, &console);
    assert!(!contains(&console.take_log(), "mitm \"bpc\""));
}

#[test]
fn starts_less_on_old_systems() {
    let _firmware = use_firmware(TargetFirmware::V1_0_0);
    let console = Console::default();
    launch_pre_sd_card_boot_programs_and_boot2(&console, &console);
    let log = console.take_log();
    assert!(!contains(&log, "6 nand"));
    assert!(contains(&log, "mitm \"bpc:c\""));

    let log = console.start();
    assert_eq!(log[..2], ["6 nand", "activate"]);
    assert!(!contains(&log, "42 nand"));
}

#[test]
fn starts_all_other_programs() {
    let _firmware = use_firmware(TargetFirmware::V12_0_0);
    let console = Console::default();
    let log = console.start();
    assert_eq!(log[..4], ["activate", "D card", "7 nand", "15 nand"]);
    assert_eq!(log[4..44], normal_programs());
    assert_eq!(log[44..], ["421 card"]);

    set_target_firmware(TargetFirmware::V11_0_1);
    let log = console.start();
    assert_eq!(log[44..], ["35 nand", "3A nand", "421 card"]);
}

#[test]
fn starts_the_tools_that_the_settings_ask_for() {
    let _firmware = use_firmware(TargetFirmware::V12_0_0);
    let start = |setting| {
        let console = Console {
            enabled_settings: [setting].to_vec(),
            ..Console::default()
        };
        console.start()[1..6].join(", ")
    };
    let with_host_tools = "B240 card, 17 card, D609 card, 420 card, 45 nand";
    assert_eq!(start("atmosphere!enable_htc"), with_host_tools);
    let with_gdb_stub = "D609 card, 7 nand, 15 nand, 45 nand, 23 nand";
    assert_eq!(start("atmosphere!enable_standalone_gdbstub"), with_gdb_stub);
    let with_log_manager = "D card, 7 nand, 420 card, 45 nand, 23 nand";
    assert_eq!(start("atmosphere!enable_log_manager"), with_log_manager);
}

#[test]
fn starts_less_in_maintenance_mode() {
    let _firmware = use_firmware(TargetFirmware::V6_2_0);
    let mut console = Console {
        pressed: [BUTTON_VOL_UP].to_vec(),
        ..Console::default()
    };
    assert!(!contains(&console.start(), "maintenance"));

    console.pressed.push(BUTTON_VOL_DN);
    let log = console.start();
    assert_eq!(log[..3], ["6 nand", "activate", "maintenance"]);
    let mut programs = common_programs();
    programs.retain(|program| *program != from_nand("42"));
    assert_eq!(log[6..41], programs);
    assert_eq!(log[41], "35 nand");

    set_target_firmware(TargetFirmware::V12_0_0);
    let console = Console {
        enabled_settings: ["boot!force_maintenance"].to_vec(),
        ..Console::default()
    };
    let log = console.start();
    assert_eq!(log[5..41], common_programs());
    assert_eq!(log[41..], ["2F nand", "421 card"]);
}

#[test]
fn starts_programs_with_a_flag() {
    let _firmware = use_firmware(TargetFirmware::V12_0_0);
    let console = Console {
        launched: [ProgramId(0x4200_0000_0000_00BB)].to_vec(),
        ..Console::default()
    };
    let contents = "/atmosphere/contents";
    let flag = "flags/boot2.flag";
    let files = &console.files;
    files.add(&format!("{contents}/42000000000000aa/{flag}"), "");
    let list = "\r\nfsp-srv\r\n\n12345678\nabc";
    files.add(&format!("{contents}/42000000000000aa/mitm.lst"), list);
    files.add(&format!("{contents}/42000000000000bb/{flag}"), "");
    files.add(&format!("{contents}/42000000000000cc/exefs.nsp"), "");
    files.add(&format!("{contents}/42000000000000d/{flag}"), "");
    files.add(&format!("{contents}/42000000000000dx/{flag}"), "");
    files.add(&format!("{contents}/42000000000000ee/{flag}"), "");
    files.add(&format!("{contents}/42000000000000ee/mitm.lst"), "");

    let log = console.start();
    let declared = [
        "declare \"fsp-srv\"",
        "declare \"12345678\"",
        "declare \"abc\"",
    ];
    assert_eq!(log[1..4], declared);
    assert_eq!(log[4], "D card");
    assert_eq!(log[47..], ["421 card", "AA card", "EE card"]);
}

#[test]
#[should_panic]
fn does_not_accept_long_names_of_services() {
    let _firmware = use_firmware(TargetFirmware::V12_0_0);
    let console = Console::default();
    let program = "/atmosphere/contents/42000000000000aa";
    let files = &console.files;
    files.add(&format!("{program}/flags/boot2.flag"), "");
    files.add(&format!("{program}/mitm.lst"), "123456789");
    console.start();
}

#[test]
fn goes_on_without_missing_programs() {
    let _firmware = use_firmware(TargetFirmware::V12_0_0);
    let console = Console {
        launch_error: Some(ncm::CONTENT_META_NOT_FOUND),
        ..Console::default()
    };
    assert_eq!(console.start().len(), 45);
}

#[test]
#[should_panic]
fn needs_enough_resources() {
    let _firmware = use_firmware(TargetFirmware::V12_0_0);
    let console = Console {
        launch_error: Some(svc::LIMIT_REACHED),
        ..Console::default()
    };
    launch_pre_sd_card_boot_programs_and_boot2(&console, &console);
}
