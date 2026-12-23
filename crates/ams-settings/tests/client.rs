// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The clients and a small server with the same interfaces.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, PoisonError};

use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, KernelEvent, set_target_firmware};
use ams_results::{Error, settings};
use ams_settings::*;
use ams_sf::*;
use ams_svc_user::simulation;
use bytemuck::Zeroable;

const NAME: SettingsName = SettingsName::new("usb");
const KEY: SettingsItemKey = SettingsItemKey::new("usb30_force_enabled");

/// What the tests see of the server.
struct Console {
    dirty: KernelEvent,
    serial_error: Mutex<Option<Error>>,
    devices: Mutex<Vec<BluetoothDevicesSettings>>,
}

/// The objects of the server. Old and new commands have different answers.
struct Service(&'static Console);

fn version(revision: u8) -> FirmwareVersion {
    let mut version = FirmwareVersion::zeroed();
    (version.major, version.minor, version.revision_major) = (3, 1, revision);
    version
}

impl ISettings for Service {
    fn get_language_code(&self) -> Result<LanguageCode> {
        Ok(Language::Dutch.code())
    }

    fn get_available_language_codes_deprecated(
        &self,
        mut codes: OutPointerArray<'_, LanguageCode>,
    ) -> Result<i32> {
        Ok(codes.copy_from(&[Language::Japanese.code()]) as i32)
    }

    fn make_language_code(&self, language: i32) -> Result<LanguageCode> {
        Ok(Language::ALL[language as usize].code())
    }

    fn get_available_language_code_count_deprecated(&self) -> Result<i32> {
        Ok(15)
    }

    fn get_region_code(&self) -> Result<RegionCode> {
        Ok(RegionCode(5))
    }

    fn get_available_language_codes(&self, mut codes: OutArray<'_, LanguageCode>) -> Result<i32> {
        let all: Vec<_> = Language::ALL
            .iter()
            .map(|language| language.code())
            .collect();
        Ok(codes.copy_from(&all) as i32)
    }

    fn get_available_language_code_count(&self) -> Result<i32> {
        Ok(18)
    }

    fn get_quest_flag(&self) -> Result<bool> {
        Ok(true)
    }
}

impl ISystemSettings for Service {
    fn get_firmware_version(&self, mut out: OutStruct<'_, FirmwareVersion>) -> Result {
        out.write(&version(0));
        Ok(())
    }

    fn get_firmware_version2(&self, mut out: OutStruct<'_, FirmwareVersion>) -> Result {
        out.write(&version(9));
        Ok(())
    }

    fn set_bluetooth_devices_settings(
        &self,
        settings: InArray<'_, BluetoothDevicesSettings>,
    ) -> Result {
        *self.0.devices.lock().unwrap() = settings.iter().collect();
        Ok(())
    }

    fn get_bluetooth_devices_settings(
        &self,
        mut settings: OutArray<'_, BluetoothDevicesSettings>,
    ) -> Result<i32> {
        Ok(settings.copy_from(&self.0.devices.lock().unwrap()) as i32)
    }

    fn get_settings_item_value_size(
        &self,
        name: InStruct<'_, SettingsName>,
        key: InStruct<'_, SettingsItemKey>,
    ) -> Result<u64> {
        if name.read() != NAME || key.read() != KEY {
            return Err(settings::SETTINGS_ITEM_NOT_FOUND);
        }
        Ok(4)
    }

    fn get_settings_item_value(
        &self,
        name: InStruct<'_, SettingsName>,
        key: InStruct<'_, SettingsItemKey>,
        mut value: OutBuffer<'_>,
    ) -> Result<u64> {
        self.get_settings_item_value_size(name, key)?;
        Ok(value.copy_from(&[1, 2, 3, 4]) as u64)
    }

    fn get_quest_flag(&self) -> Result<bool> {
        Ok(true)
    }

    fn get_debug_mode_flag(&self) -> Result<bool> {
        Ok(false)
    }

    fn get_serial_number(&self) -> Result<SerialNumber> {
        Ok(SerialNumber(*b"system serial\0\0\0\0\0\0\0\0\0\0\0"))
    }

    fn get_product_model(&self) -> Result<ProductModel> {
        Ok(ProductModel::NX)
    }

    fn acquire_fatal_dirty_flag_event_handle(&self) -> Result<OutCopyHandle> {
        Ok(OutCopyHandle::Kept(self.0.dirty.readable().unwrap()))
    }

    fn get_fatal_dirty_flags(&self) -> Result<[u64; 2]> {
        Ok([1, 1 << 40])
    }

    fn get_in_repair_process_enable_flag(&self) -> Result<bool> {
        Ok(true)
    }

    fn get_error_report_share_permission(&self) -> Result<ErrorReportSharePermission> {
        Ok(ErrorReportSharePermission::DENIED)
    }

    fn get_requires_run_repair_time_reviser(&self) -> Result<bool> {
        Ok(true)
    }

    fn get_platform_region(&self) -> Result<PlatformRegion> {
        Ok(PlatformRegion::CHINA)
    }
}

impl IFactorySettings for Service {
    fn get_configuration_id1(&self) -> Result<ConfigurationId1> {
        let mut id = ConfigurationId1::zeroed();
        id.0[..4].copy_from_slice(b"NX_1");
        Ok(id)
    }

    fn get_serial_number(&self) -> Result<SerialNumber> {
        match *self.0.serial_error.lock().unwrap() {
            Some(error) => Err(error),
            None => Ok(SerialNumber(*b"factory serial\0\0\0\0\0\0\0\0\0\0")),
        }
    }
}

struct Fixture {
    console: &'static Console,
    settings: Settings,
    system: SystemSettings,
    factory: FactorySettings,
}

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn with_clients(test: impl FnOnce(&Fixture) + Send + 'static) {
    // The version is a global variable, so only one test can run at a time.
    static VERSION: Mutex<()> = Mutex::new(());
    let _guard = VERSION.lock().unwrap_or_else(PoisonError::into_inner);
    simulation::run(move || {
        set_target_firmware(TargetFirmware::CURRENT);
        let console = shared(Console {
            dirty: KernelEvent::create(ClearMode::Manual).unwrap(),
            serial_error: Mutex::new(None),
            devices: Mutex::new(Vec::new()),
        });
        let pool = shared(ObjectPool::<Service, 3>::new());
        let server = shared(ServerManager::<0, 3, 0x400, 0, 0>::new());
        let storage = shared(ThreadStorage::<0x8000>::new());
        let thread = storage
            .spawn(&ThreadOptions::new("server", 16), || server.run())
            .unwrap();

        let settings: Object<dyn ISettings> = pool.insert(Service(console)).unwrap();
        let system: Object<dyn ISystemSettings> = pool.insert(Service(console)).unwrap();
        let factory: Object<dyn IFactorySettings> = pool.insert(Service(console)).unwrap();
        let session = |handle: Result<_>| Session::new(handle.unwrap()).unwrap();
        let fixture = Fixture {
            console,
            settings: Settings::from_session(session(server.connect(settings))),
            system: SystemSettings::from_session(session(server.connect(system))),
            factory: FactorySettings::from_session(session(server.connect(factory))),
        };
        test(&fixture);
        drop(fixture);
        server.request_stop();
        thread.join();
    });
}

#[test]
fn reads_settings_of_the_user() {
    with_clients(|fixture| {
        let settings = &fixture.settings;
        assert_eq!(settings.language_code(), Ok(Language::Dutch.code()));
        assert_eq!(settings.region_code(), Ok(SystemRegionCode::CHINA));

        let commands = settings.commands();
        let mut codes = [LanguageCode::default(); 20];
        assert_eq!(commands.get_available_language_codes(&mut codes), Ok(18));
        assert_eq!(codes[17], Language::BrazilianPortuguese.code());
        assert_eq!(commands.make_language_code(3), Ok(Language::German.code()));
        set_target_firmware(TargetFirmware::V3_0_2);
        let mut codes = [LanguageCode::default(); 20];
        let count = commands.get_available_language_codes_deprecated(&mut codes);
        assert_eq!(count, Ok(1));
        assert_eq!(codes[0], Language::Japanese.code());
    });
}

#[test]
fn chooses_the_command_for_the_version() {
    with_clients(|fixture| {
        let system = &fixture.system;
        assert_eq!(system.firmware_version().unwrap().revision_major, 9);
        assert_eq!(system.platform_region(), Ok(PlatformRegion::CHINA));
        set_target_firmware(TargetFirmware::V2_3_0);
        assert_eq!(system.firmware_version().unwrap().revision_major, 0);
        assert_eq!(system.platform_region(), Ok(PlatformRegion::GLOBAL));
    });
}

#[test]
fn reads_settings_for_developers() {
    with_clients(|fixture| {
        let system = &fixture.system;
        assert_eq!(system.item_size(&NAME, &KEY), Ok(4));
        assert_eq!(system.item(&NAME, &KEY), Ok(0x0403_0201u32));
        let mut start = [0; 2];
        assert_eq!(system.read_item(&NAME, &KEY, &mut start), Ok(2));
        assert_eq!(start, [1, 2]);
        let other = SettingsItemKey::new("other");
        assert_eq!(
            system.item::<u32>(&NAME, &other),
            Err(settings::SETTINGS_ITEM_NOT_FOUND)
        );
    });
}

#[test]
fn does_not_guess_the_type_of_a_setting() {
    with_clients(|fixture| {
        let read = AssertUnwindSafe(|| fixture.system.item::<u64>(&NAME, &KEY));
        assert!(catch_unwind(read).is_err());
    });
}

#[test]
fn reads_facts_about_the_console() {
    with_clients(|fixture| {
        let system = &fixture.system;
        assert_eq!(system.is_debug_mode_enabled(), Ok(false));
        assert_eq!(system.is_quest(), Ok(true));
        assert_eq!(system.is_in_repair(), Ok(true));
        assert_eq!(system.requires_repair_time_reviser(), Ok(true));
        assert_eq!(system.product_model(), Ok(ProductModel::NX));
        assert_eq!(
            system.error_report_share_permission(),
            Ok(ErrorReportSharePermission::DENIED)
        );
        assert_eq!(system.serial_number().unwrap().as_bytes(), b"system serial");
        assert_eq!(system.fatal_dirty_flags(), Ok([1, 1 << 40]));

        let event = system.fatal_dirty_event().unwrap();
        assert!(!event.try_wait());
        fixture.console.dirty.signal();
        assert!(event.try_wait());
    });
}

#[test]
fn copies_devices_in_both_directions() {
    with_clients(|fixture| {
        let mut device = BluetoothDevicesSettings::zeroed();
        device.address = [1, 2, 3, 4, 5, 6];
        fixture.system.set_bluetooth_devices(&[device; 2]).unwrap();
        let mut devices = [BluetoothDevicesSettings::zeroed(); 10];
        assert_eq!(fixture.system.bluetooth_devices(&mut devices), Ok(2));
        assert_eq!(devices[1].address, device.address);
        assert_eq!(devices[2].address, [0; 6]);
    });
}

#[test]
fn accepts_damaged_data_of_the_factory() {
    with_clients(|fixture| {
        let factory = &fixture.factory;
        let serial_number = factory.serial_number().unwrap();
        assert_eq!(serial_number.as_bytes(), b"factory serial");
        assert_eq!(factory.configuration_id1().unwrap().as_bytes(), b"NX_1");
        for error in [
            settings::CALIBRATION_DATA_FILE_SYSTEM_CORRUPTED,
            settings::CALIBRATION_DATA_CRC_ERROR,
        ] {
            *fixture.console.serial_error.lock().unwrap() = Some(error);
            assert_eq!(factory.serial_number(), Err(error));
        }
    });
}
