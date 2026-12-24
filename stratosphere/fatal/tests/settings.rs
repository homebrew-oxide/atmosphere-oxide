// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the program reads from the settings, and what an unfinished repair does.

mod common;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ams_dd::DeviceCode;
use ams_fatal_server::{Config, check_repair_status, is_repair_tool_inserted};
use ams_gpio::{Direction, Pad, Value, device_code};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{ddsf, fatal, settings};
use ams_settings::{FirmwareVersion, SettingsItemKey, SettingsName, SystemSettings};
use ams_sf::{
    InStruct, Object, OutBuffer, OutStruct, Result, ServerManager, Session, TargetFirmware,
    interface,
};
use ams_svc_user::simulation::now;
use ams_util::TimeSpan;
use bytemuck::Zeroable;
use common::*;
use nx_mock::{Answer, Mock};

type Item = (&'static str, &'static str, Vec<u8>);

#[derive(Debug, Default)]
struct Settings {
    items: Vec<Item>,
    is_quest: bool,
    is_in_repair: bool,
    requires_time_reviser: bool,
}

interface! {
    /// The commands of `set:sys` that the program uses.
    trait ISettings(0) => SettingsClient {
        [4] fn firmware_version(&self, out: OutStruct<'_, FirmwareVersion>) -> Result;
        [38] fn item(
            &self,
            name: InStruct<'_, SettingsName>,
            key: InStruct<'_, SettingsItemKey>,
            value: OutBuffer<'_>,
        ) -> Result<u64>;
        [47] fn is_quest(&self) -> Result<bool>;
        [115] fn is_in_repair(&self) -> Result<bool>;
        [141] fn requires_time_reviser(&self) -> Result<bool>;
    }
}

impl ISettings for Settings {
    fn firmware_version(&self, mut out: OutStruct<'_, FirmwareVersion>) -> Result {
        let mut version = FirmwareVersion::zeroed();
        version.display_version[..6].copy_from_slice(b"20.1.5");
        out.write(&version);
        Ok(())
    }

    fn item(
        &self,
        name: InStruct<'_, SettingsName>,
        key: InStruct<'_, SettingsItemKey>,
        mut value: OutBuffer<'_>,
    ) -> Result<u64> {
        let (name, key) = (name.read(), key.read());
        let mut items = self.items.iter();
        let item = items
            .find(|item| SettingsName::new(item.0) == name && SettingsItemKey::new(item.1) == key);
        let (_, _, bytes) = item.ok_or(settings::SETTINGS_ITEM_NOT_FOUND)?;
        Ok(value.copy_from(bytes) as u64)
    }

    fn is_quest(&self) -> Result<bool> {
        Ok(self.is_quest)
    }

    fn is_in_repair(&self) -> Result<bool> {
        Ok(self.is_in_repair)
    }

    fn requires_time_reviser(&self) -> Result<bool> {
        Ok(self.requires_time_reviser)
    }
}

fn with_settings(version: TargetFirmware, settings: Settings, test: impl FnOnce(&SystemSettings)) {
    run(version, || {
        let server = shared(ServerManager::<0, 1, 0x400>::new());
        let storage = shared(ThreadStorage::<0x8000>::new());
        let thread = storage
            .spawn(&ThreadOptions::new("server", 16), || server.run())
            .unwrap();
        let object: Object<dyn ISettings> = Object::from_static(shared(settings));
        let session = Session::new(server.connect(object).unwrap()).unwrap();
        let client = SystemSettings::from_session(session);
        test(&client);
        drop(client);
        server.request_stop();
        thread.join();
    });
}

fn items(shows_crashes: u8, reboot_interval: Vec<u8>) -> Vec<Item> {
    vec![
        ("fatal", "transition_to_fatal", vec![shows_crashes]),
        (
            "fatal",
            "quest_reboot_interval_second",
            60_u64.to_le_bytes().into(),
        ),
        ("atmosphere", "fatal_auto_reboot_interval", reboot_interval),
    ]
}

#[test]
fn reads_the_settings_for_a_crash() {
    for (bytes, interval) in [
        (0_u64.to_le_bytes().to_vec(), None),
        (
            1500_u64.to_le_bytes().to_vec(),
            Some(TimeSpan::from_millis(1500)),
        ),
        // The setting has another type.
        (vec![9; 4], None),
    ] {
        let settings = Settings {
            items: items(1, bytes),
            is_quest: true,
            ..Settings::default()
        };
        with_settings(TargetFirmware::CURRENT, settings, |settings| {
            let config = Config::read(settings);
            assert_eq!(config.firmware_version.display_version(), b"20.1.5");
            assert!(config.is_quest && config.shows_crashes);
            assert_eq!(config.quest_reboot_interval, TimeSpan::from_secs(60));
            assert_eq!(config.auto_reboot_interval, interval);
        });
    }
}

#[test]
fn needs_its_settings() {
    let settings = Settings {
        items: items(0, vec![0; 8]),
        ..Settings::default()
    };
    with_settings(TargetFirmware::CURRENT, settings, |settings| {
        assert!(!Config::read(settings).shows_crashes);
    });
    with_settings(TargetFirmware::CURRENT, Settings::default(), |settings| {
        assert!(catch_unwind(AssertUnwindSafe(|| Config::read(settings))).is_err());
    });
}

/// The button for more volume, which the user holds until some time.
struct Button(TimeSpan);

impl Pad for Button {
    fn direction(&self) -> Result<Direction> {
        Ok(Direction::Input)
    }

    fn set_direction(&self, direction: Direction) -> Result {
        assert_eq!(direction, Direction::Input);
        Ok(())
    }

    fn value(&self) -> Result<Value> {
        Ok(if now() < self.0 {
            Value::Low
        } else {
            Value::High
        })
    }

    fn set_value(&self, _: Value) -> Result {
        panic!("the button is an input")
    }
}

/// Starts the program and returns the error that it shows.
fn start(
    version: TargetFirmware,
    settings: Settings,
    held_for: Option<TimeSpan>,
    has_cartridge: bool,
) -> Option<ams_results::Error> {
    let error = Cell::new(None);
    with_settings(version, settings, |settings| {
        let service = service(config());
        let open_pad = |code: DeviceCode| {
            assert_eq!(code, device_code::BUTTON_VOL_UP);
            held_for.map(Button).ok_or(ddsf::DEVICE_CODE_NOT_FOUND)
        };
        check_repair_status(service, settings, open_pad, || has_cartridge);
        let incidents = service.system().incidents.lock().unwrap();
        error.set(incidents.first().map(|incident| incident.crash.error));
    });
    error.get()
}

#[test]
fn a_repair_needs_a_button() {
    let settings = || Settings {
        is_in_repair: true,
        ..Settings::default()
    };
    let current = TargetFirmware::CURRENT;
    let error = Some(fatal::IN_REPAIR_WITHOUT_VOL_HELD);
    let second = TimeSpan::from_secs(1);
    let short = TimeSpan::from_millis(850);
    assert_eq!(start(current, settings(), Some(second), false), None);
    assert_eq!(start(current, settings(), Some(short), false), error);
    assert_eq!(start(current, settings(), None, false), error);
    assert_eq!(start(TargetFirmware::V2_3_0, settings(), None, false), None);
    assert_eq!(start(current, Settings::default(), None, true), None);
}

#[test]
fn a_repair_of_the_clock_stops_the_console() {
    let settings = || Settings {
        requires_time_reviser: true,
        ..Settings::default()
    };
    let current = TargetFirmware::CURRENT;
    let error = Some(fatal::IN_REPAIR_WITHOUT_TIME_REVISER_CARTRIDGE);
    assert_eq!(start(current, settings(), None, true), error);
    assert_eq!(start(current, settings(), None, false), None);
    assert_eq!(start(TargetFirmware::V4_1_0, settings(), None, true), None);
}

#[test]
fn finds_the_cartridge_for_repairs() {
    // Answers whether there is a card, its handle and its attributes.
    let check = |answers: &'static [Answer]| {
        let mock = Mock::new();
        let services = connect(&mock, TargetFirmware::CURRENT);
        mock.serve(move |request, _| match request.command() {
            200 => answers.first().cloned(),
            202 => Some(answers.get(1).cloned().unwrap()),
            205 => {
                assert_eq!(request.data()[..4], [7, 0, 0, 0]);
                Some(answers.get(2).cloned().unwrap())
            }
            _ => None,
        });
        is_repair_tool_inserted(&services)
    };
    let answers = |is_inserted: u8, attributes: u8| -> &'static [Answer] {
        vec![
            Answer::new().data(&[is_inserted]),
            Answer::new().data(&[7, 0, 0, 0]),
            Answer::new().data(&[attributes]),
        ]
        .leak()
    };
    assert_eq!(check(answers(1, 0b100)), Ok(true));
    assert_eq!(check(answers(1, 0b011)), Ok(false));
    assert_eq!(check(answers(0, 0b100)), Ok(false));
    let error = nx_sf::ResultCode::new(2, 2503);
    assert_eq!(check(vec![Answer::error(error)].leak()), Err(error));
}
