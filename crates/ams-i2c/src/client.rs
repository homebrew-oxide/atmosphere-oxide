// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client of the service that owns the buses.

use ams_common::TargetFirmware;
use ams_dd::DeviceCode;
use ams_os::{expect_success, target_firmware};
use ams_results::{ddsf, sf};
use ams_sf::{Result, Session};

use crate::{
    Device, DeviceName, ManagerClient, SessionClient, TransactionOption, is_power_bus_device,
};

/// The connection to both services.
#[derive(Debug)]
pub struct Client {
    devices: ManagerClient<Session>,
    power_bus: ManagerClient<Session>,
}

impl Client {
    /// Uses sessions of `i2c` and of `i2c:pcv`, which has the voltage regulators.
    #[doc(alias = "InitializeWith")]
    pub fn new(devices: Session, power_bus: Session) -> Self {
        Self {
            devices: devices.into(),
            power_bus: power_bus.into(),
        }
    }

    /// Opens a device.
    #[doc(alias = "OpenSession")]
    pub fn open_device(&self, code: DeviceCode) -> Result<DeviceSession> {
        let manager = match is_power_bus_device(code) {
            true => &self.power_bus,
            false => &self.devices,
        };
        let session = if target_firmware() >= TargetFirmware::V6_0_0 {
            manager.open_session2(code.value())?
        } else {
            let name = DeviceName::from_device_code(code).ok_or(ddsf::DEVICE_CODE_NOT_FOUND)?;
            manager.open_session(name as u32)?
        };
        session.map(DeviceSession).ok_or(sf::PRECONDITION_VIOLATION)
    }
}

/// An open device of a [`Client`].
#[derive(Debug)]
pub struct DeviceSession(SessionClient<Session>);

impl Device for DeviceSession {
    fn send(&self, data: &[u8], option: TransactionOption) -> Result {
        self.0.send(data, option.bits())
    }

    fn receive(&self, buffer: &mut [u8], option: TransactionOption) -> Result {
        self.0.receive(buffer, option.bits())
    }

    fn execute_command_list(&self, buffer: &mut [u8], commands: &[u8]) -> Result {
        self.0.execute_command_list(buffer, commands)
    }

    /// # Panics
    ///
    /// Panics if the service has no such command, which is so before 6.0.0 and after 22.5.0.
    fn set_retry_policy(&self, max_retry_count: i32, retry_interval_us: i32) {
        expect_success(self.0.set_retry_policy(max_retry_count, retry_interval_us));
    }
}
