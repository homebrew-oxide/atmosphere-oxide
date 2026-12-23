// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client with the service on the driver, and with one that also has interrupts.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use ams_common::TargetFirmware;
use ams_dd::DeviceCode;
use ams_ddsf::AccessMode;
use ams_gpio::client::Client;
use ams_gpio::driver::{self, Driver};
use ams_gpio::server::{Manager, ServedPad};
use ams_gpio::{
    Direction, IManager, IPadSession, InterruptMode, InterruptStatus, ManagerClient, Pad, PadName,
    Value, device_code,
};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, KernelEvent, set_target_firmware};
use ams_reg::{Register, RegisterValue, Registers};
use ams_results::{Result, ddsf, gpio, sf};
use ams_sf::{Object, ObjectPool, OutCopyHandle, ServerManager, Session};
use ams_svc_user::simulation;
use ams_tegra::gpio::Gpio;

const MASKED: usize = 0x80;

/// Registers in memory that can change single pins like the console.
struct Controllers([AtomicU32; 0x400]);

impl Registers<Gpio> for &'static Controllers {
    fn read<T: RegisterValue>(&self, register: Register<Gpio, T>) -> T {
        T::from_u32(self.0[register.offset() / 4].load(Relaxed))
    }

    fn write<T: RegisterValue>(&self, register: Register<Gpio, T>, value: T) {
        let (offset, value) = (register.offset(), value.low_u32());
        if offset & MASKED == 0 {
            self.0[offset / 4].store(value, Relaxed);
        } else {
            let (mask, register) = (value >> 8, &self.0[(offset - MASKED) / 4]);
            register.store(register.load(Relaxed) & !mask | value & mask, Relaxed);
        }
    }
}

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// Runs a test with a server for this object.
fn with_server(
    firmware: TargetFirmware,
    manager: Object<dyn IManager>,
    test: impl FnOnce(&dyn Fn() -> Session),
) {
    simulation::run(|| {
        set_target_firmware(firmware);
        let server: &'static ServerManager<0, 6, 0x400> = shared(ServerManager::new());
        let storage = shared(ThreadStorage::<0x4000>::new());
        let thread = storage.spawn(&ThreadOptions::new("server", 16), || server.run());
        test(&|| Session::new(server.connect(manager.clone()).unwrap()).unwrap());
        server.request_stop();
        thread.unwrap().join();
        set_target_firmware(TargetFirmware::CURRENT);
    });
}

type DrivenPad = driver::PadSession<'static, &'static Controllers>;

static CONTROLLERS: Controllers = Controllers([const { AtomicU32::new(0) }; 0x400]);
static DRIVER: Driver<&Controllers> = Driver::new(&CONTROLLERS);
static PADS: ObjectPool<ServedPad<DrivenPad>, 2> = ObjectPool::new();
static MANAGER: Manager<DrivenPad, 2> =
    Manager::new(|code, mode| DRIVER.open_pad(code, mode), &PADS);

#[test]
fn service_uses_the_driver() {
    for firmware in [TargetFirmware::V6_2_0, TargetFirmware::V7_0_0] {
        with_server(firmware, Object::from_static(&MANAGER), |connect| {
            let client = Client::new(connect());
            let pad = client.open_pad(device_code::POW_SD_EN).unwrap();
            pad.set_direction(Direction::Output).unwrap();
            assert_eq!(pad.direction(), Ok(Direction::Output));
            pad.set_direction(Direction::Input).unwrap();
            assert_eq!(pad.direction(), Ok(Direction::Input));

            let local = DRIVER
                .open_pad(device_code::POW_SD_EN, AccessMode::READ)
                .unwrap();
            assert_eq!(local.value(), pad.value());
            assert_eq!(pad.set_interrupt_enabled(true), Err(sf::NOT_SUPPORTED));

            let raw = ManagerClient::from(connect());
            let reader = raw
                .open_session(device_code::BUTTON_VOL_UP.value(), AccessMode::READ.bits())
                .unwrap()
                .unwrap();
            assert_eq!(reader.get_direction(), Ok(0));
            assert_eq!(reader.set_value(1), Err(ddsf::PERMISSION_DENIED));
            assert_eq!(reader.set_value(2), Err(gpio::INVALID_ARGUMENT));
            assert_eq!(
                reader.set_direction_deprecated(2),
                Err(gpio::INVALID_ARGUMENT)
            );

            let full = raw.open_session_deprecated(PadName::ButtonVolDn as u32);
            assert_eq!(full.unwrap_err(), ddsf::OUT_OF_RESOURCE);
            drop(reader);
            let unknown = client.open_pad(DeviceCode::new(1));
            assert_eq!(unknown.unwrap_err(), ddsf::DEVICE_CODE_NOT_FOUND);
            let unknown = raw.open_session_deprecated(u32::MAX);
            assert_eq!(unknown.unwrap_err(), ddsf::DEVICE_CODE_NOT_FOUND);
        });
        assert!(PADS.is_empty());
    }
}

macro_rules! not_supported {
    ($(fn $name:ident($($argument:ty),*) -> $result:ty;)+) => {
        $(
            fn $name(&self, $(_: $argument),*) -> $result {
                Err(sf::NOT_SUPPORTED)
            }
        )+
    };
}

/// A service with one pad, whose log has the commands and their arguments.
struct FakeManager {
    log: Mutex<Vec<(&'static str, u32)>>,
    interrupt: Mutex<Option<KernelEvent>>,
}

struct FakePad(&'static FakeManager);

impl FakeManager {
    fn log(&self, command: &'static str, argument: u32) -> Result {
        self.log.lock().unwrap().push((command, argument));
        Ok(())
    }

    fn open(&self) -> Result<Object<dyn IPadSession>> {
        static PADS: ObjectPool<FakePad, 1> = ObjectPool::new();
        PADS.insert(FakePad(&FAKE)).ok_or(ddsf::OUT_OF_RESOURCE)
    }
}

static FAKE: FakeManager = FakeManager {
    log: Mutex::new(Vec::new()),
    interrupt: Mutex::new(None),
};

impl IManager for FakeManager {
    fn open_session_deprecated(&self, pad_name: u32) -> Result<Object<dyn IPadSession>> {
        self.log("open by name", pad_name)?;
        self.open()
    }

    fn open_session(&self, code: u32, access_mode: u32) -> Result<Object<dyn IPadSession>> {
        self.log("open", code)?;
        self.log("open for", access_mode)?;
        self.open()
    }

    fn is_wake_event_active_deprecated(&self, pad_name: u32) -> Result<bool> {
        self.log("wake event by name", pad_name)?;
        Ok(true)
    }

    fn is_wake_event_active(&self, code: u32) -> Result<bool> {
        self.log("wake event", code)?;
        Ok(true)
    }

    not_supported! {
        fn open_session_for_dev_deprecated(i32) -> Result<Object<dyn IPadSession>>;
        fn open_session_for_test_deprecated(u32) -> Result<Object<dyn IPadSession>>;
        fn get_wake_event_active_flag_set_deprecated() -> Result<[u64; 2]>;
        fn set_wake_event_active_flag_set_for_debug_deprecated(u32, bool) -> Result;
        fn set_wake_pin_debug_mode(i32) -> Result;
        fn set_wake_event_active_flag_set_for_debug(u32, bool) -> Result;
        fn dump_state_for_debug(u32, u32) -> Result;
    }
}

impl IPadSession for FakePad {
    fn set_interrupt_mode(&self, mode: u32) -> Result {
        self.0.log("mode", mode)
    }

    fn get_interrupt_mode(&self) -> Result<u32> {
        Ok(3)
    }

    fn set_interrupt_enable(&self, enable: bool) -> Result {
        self.0.log("enable", enable.into())
    }

    fn get_interrupt_enable(&self) -> Result<bool> {
        Ok(true)
    }

    fn get_interrupt_status(&self) -> Result<u32> {
        Ok(1)
    }

    fn clear_interrupt_status(&self) -> Result {
        self.0.log("clear", 0)
    }

    fn bind_interrupt(&self) -> Result<OutCopyHandle> {
        let event = KernelEvent::create(ClearMode::Manual)?;
        let handle = event.readable().unwrap();
        *self.0.interrupt.lock().unwrap() = Some(event);
        Ok(OutCopyHandle::Kept(handle))
    }

    fn unbind_interrupt(&self) -> Result {
        *self.0.interrupt.lock().unwrap() = None;
        self.0.log("unbind", 0)
    }

    fn set_debounce_enabled(&self, enable: bool) -> Result {
        self.0.log("debounce", enable.into())
    }

    fn get_debounce_enabled(&self) -> Result<bool> {
        Ok(true)
    }

    fn set_debounce_time(&self, ms: i32) -> Result {
        self.0.log("debounce time", ms as u32)
    }

    fn get_debounce_time(&self) -> Result<i32> {
        Ok(20)
    }

    /// Returns a number that does not exist.
    fn get_value(&self) -> Result<u32> {
        Ok(2)
    }

    not_supported! {
        fn set_direction_deprecated(u32) -> Result;
        fn get_direction() -> Result<u32>;
        fn set_value(u32) -> Result;
        fn set_value_for_sleep_state(u32) -> Result;
        fn get_max_debounce_time() -> Result<u32>;
        fn set_direction_input() -> Result;
        fn set_direction_output(u32) -> Result;
        fn set_unknown_enabled(bool) -> Result;
        fn get_unknown_enabled() -> Result<bool>;
    }
}

#[test]
fn client_binds_interrupts() {
    let take_log = || std::mem::take(&mut *FAKE.log.lock().unwrap());
    let signal = || FAKE.interrupt.lock().unwrap().as_ref().unwrap().signal();
    let code = device_code::BUTTON_VOL_UP;
    let name = PadName::ButtonVolUp as u32;
    for firmware in [TargetFirmware::V6_2_0, TargetFirmware::V7_0_0] {
        with_server(firmware, Object::from_static(&FAKE), |connect| {
            let client = Client::new(connect());
            let pad = client.open_pad(code).unwrap();
            assert_eq!(client.is_wake_event_active(code), Ok(true));
            let expected = if firmware < TargetFirmware::V7_0_0 {
                vec![("open by name", name), ("wake event by name", name)]
            } else {
                let code = code.value();
                vec![("open", code), ("open for", 3), ("wake event", code)]
            };
            assert_eq!(take_log(), expected);

            pad.set_interrupt_mode(InterruptMode::AnyEdge).unwrap();
            pad.set_interrupt_enabled(true).unwrap();
            pad.clear_interrupt_status().unwrap();
            pad.set_debounce_enabled(true).unwrap();
            pad.set_debounce_time(128).unwrap();
            let expected = [("mode", 4), ("enable", 1), ("clear", 0), ("debounce", 1)];
            let log = take_log();
            assert_eq!(log[..4], expected);
            assert_eq!(log[4..], [("debounce time", 128)]);
            assert_eq!(pad.interrupt_mode(), Ok(InterruptMode::FallingEdge));
            assert_eq!(pad.is_interrupt_enabled(), Ok(true));
            assert_eq!(pad.interrupt_status(), Ok(InterruptStatus::Active));
            assert_eq!(pad.is_debounce_enabled(), Ok(true));
            assert_eq!(pad.debounce_time(), Ok(20));
            assert_eq!(pad.value(), Err::<Value, _>(gpio::INVALID_ARGUMENT));

            let event = pad.bind_interrupt().unwrap();
            assert!(!event.try_wait());
            signal();
            assert!(event.try_wait() && event.try_wait());
            event.clear();
            assert!(!event.try_wait());
            pad.unbind_interrupt(event).unwrap();
            assert_eq!(take_log(), [("unbind", 0)]);

            let _event = pad.bind_interrupt().unwrap();
            drop(pad);
            assert_eq!(take_log(), [("unbind", 0)]);
        });
    }
}
