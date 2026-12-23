// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{
    InAutoSelectBuffer, InBuffer, InPointerArray, Object, OutAutoSelectBuffer, OutBuffer, Result,
    interface,
};

interface! {
    /// The service itself, which opens devices.
    ///
    /// There are two of them, and the second one only has the devices for which
    /// [`is_power_bus_device`](crate::is_power_bus_device) is true.
    pub trait IManager(0xE4C9_D8F0) => ManagerClient {
        /// Opens any address of a [`BusName`](crate::BusName).
        [0] fn open_session_for_dev(
            &self,
            bus: i32,
            address: u16,
            addressing_mode: u32,
            speed_mode: u32,
        ) -> Result<Object<dyn ISession>>;
        /// Opens a [`DeviceName`](crate::DeviceName).
        [1] fn open_session(&self, device: u32) -> Result<Object<dyn ISession>>;
        [2, V1_0_0..=V5_1_0] fn has_device(&self, device: u32) -> Result<bool>;
        [3, V1_0_0..=V5_1_0] fn has_device_for_dev(&self, device: u32) -> Result<bool>;
        /// Opens a [`DeviceCode`](ams_dd::DeviceCode).
        [4, V6_0_0..] fn open_session2(&self, device_code: u32) -> Result<Object<dyn ISession>>;
    }
}

interface! {
    /// An open device. An `option` has the bits of [`TransactionOption`](crate::TransactionOption).
    pub trait ISession(0x4015_4EFE) => SessionClient {
        [0, V1_0_0..=V5_1_0] fn send_old(&self, data: InBuffer<'_>, option: u32) -> Result;
        [1, V1_0_0..=V5_1_0] fn receive_old(&self, buffer: OutBuffer<'_>, option: u32) -> Result;
        [2, V1_0_0..=V5_1_0] fn execute_command_list_old(
            &self,
            buffer: OutBuffer<'_>,
            commands: InPointerArray<'_, u8>,
        ) -> Result;
        [10] fn send(&self, data: InAutoSelectBuffer<'_>, option: u32) -> Result;
        [11] fn receive(&self, buffer: OutAutoSelectBuffer<'_>, option: u32) -> Result;
        [12] fn execute_command_list(
            &self,
            buffer: OutAutoSelectBuffer<'_>,
            commands: InPointerArray<'_, u8>,
        ) -> Result;
        [13, V6_0_0..=V22_5_0] fn set_retry_policy(
            &self,
            max_retry_count: i32,
            retry_interval_us: i32,
        ) -> Result;
    }
}
