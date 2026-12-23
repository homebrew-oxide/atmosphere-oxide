// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client and the service, with a channel that only remembers its settings.

use std::sync::Mutex;

use ams_common::TargetFirmware;
use ams_dd::DeviceCode;
use ams_os::set_target_firmware;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_pwm::client::Client;
use ams_pwm::server::{Manager, ServedChannel};
use ams_pwm::{Channel, ChannelName, IManager, ManagerClient, device_code};
use ams_results::{Result, ddsf, pwm, sf, svc};
use ams_sf::{Object, ObjectPool, ServerManager, Session};
use ams_svc_user::simulation;
use ams_util::TimeSpan;

#[derive(Default)]
struct Settings {
    period: TimeSpan,
    duty: i32,
    is_enabled: bool,
    scale: f64,
}

struct FakeChannel(Mutex<Settings>);

impl FakeChannel {
    fn open(code: DeviceCode) -> Result<Self> {
        match code {
            device_code::CPU_FAN => Ok(Self(Mutex::default())),
            _ => Err(ddsf::DEVICE_CODE_NOT_FOUND),
        }
    }

    fn with<T>(&self, action: impl FnOnce(&mut Settings) -> T) -> Result<T> {
        Ok(action(&mut self.0.lock().unwrap()))
    }
}

impl Channel for FakeChannel {
    fn period(&self) -> Result<TimeSpan> {
        self.with(|settings| settings.period)
    }

    fn set_period(&self, period: TimeSpan) -> Result {
        self.with(|settings| settings.period = period)
    }

    fn duty(&self) -> Result<i32> {
        self.with(|settings| settings.duty)
    }

    fn set_duty(&self, duty: i32) -> Result {
        match duty {
            0..=256 => self.with(|settings| settings.duty = duty),
            _ => Err(pwm::INVALID_ARGUMENT),
        }
    }

    fn is_enabled(&self) -> Result<bool> {
        self.with(|settings| settings.is_enabled)
    }

    fn set_enabled(&self, is_enabled: bool) -> Result {
        self.with(|settings| settings.is_enabled = is_enabled)
    }

    fn scale(&self) -> Result<f64> {
        self.with(|settings| settings.scale)
    }

    fn set_scale(&self, percent: f64) -> Result {
        self.with(|settings| settings.scale = percent)
    }
}

static CHANNELS: ObjectPool<ServedChannel<FakeChannel>, 1> = ObjectPool::new();
static MANAGER: Manager<FakeChannel, 1> = Manager::new(FakeChannel::open, &CHANNELS);

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

#[test]
fn client_controls_channels() {
    let period = TimeSpan::from_millis(3);
    for firmware in [
        TargetFirmware::V5_1_0,
        TargetFirmware::V13_2_1,
        TargetFirmware::V14_0_0,
    ] {
        simulation::run(|| {
            set_target_firmware(firmware);
            let server: &'static ServerManager<0, 4, 0> = shared(ServerManager::new());
            let storage = shared(ThreadStorage::<0x4000>::new());
            let thread = storage.spawn(&ThreadOptions::new("server", 16), || server.run());
            let connect = || {
                let object = Object::<dyn IManager>::from_static(&MANAGER);
                Session::new(server.connect(object).unwrap()).unwrap()
            };

            let client = Client::new(connect());
            let fan = client.open_channel(device_code::CPU_FAN).unwrap();
            fan.set_period(period).unwrap();
            assert_eq!(fan.period(), Ok(period));
            fan.set_enabled(true).unwrap();
            assert_eq!(fan.is_enabled(), Ok(true));
            if firmware <= TargetFirmware::V13_2_1 {
                fan.set_duty(77).unwrap();
                assert_eq!(fan.duty(), Ok(77));
                assert_eq!(fan.set_duty(257), Err(pwm::INVALID_ARGUMENT));
            }
            if firmware >= TargetFirmware::V6_0_0 {
                fan.set_scale(12.5).unwrap();
                assert_eq!(fan.scale(), Ok(12.5));
            }

            let missing = client.open_channel(device_code::LCD_BACKLIGHT);
            assert_eq!(missing.unwrap_err(), ddsf::DEVICE_CODE_NOT_FOUND);
            let raw = ManagerClient::from(connect());
            let full = raw.open_session(ChannelName::CpuFan as u32);
            assert_eq!(full.unwrap_err(), ddsf::OUT_OF_RESOURCE);
            for name in [0, 4] {
                let unknown = raw.open_session(name);
                assert_eq!(unknown.unwrap_err(), ddsf::DEVICE_CODE_NOT_FOUND);
            }
            let by_number = raw.open_session_for_dev(1);
            assert_eq!(by_number.unwrap_err(), sf::NOT_SUPPORTED);

            // The server closes the session after a command that it does not have.
            if firmware < TargetFirmware::V6_0_0 {
                assert_eq!(fan.scale(), Err(svc::SESSION_CLOSED));
            } else if firmware > TargetFirmware::V13_2_1 {
                assert_eq!(fan.duty(), Err(svc::SESSION_CLOSED));
            }
            drop((fan, client, raw));
            server.request_stop();
            thread.unwrap().join();
            assert!(CHANNELS.is_empty());
            set_target_firmware(TargetFirmware::CURRENT);
        });
    }
}
