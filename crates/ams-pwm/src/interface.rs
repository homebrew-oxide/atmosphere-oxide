// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{Object, Result, interface};

interface! {
    /// The service itself, which opens channels.
    pub trait IManager(0xBC38_2479) => ManagerClient {
        /// Opens a channel by its number in the controller.
        [0] fn open_session_for_dev(&self, channel: i32) -> Result<Object<dyn IChannelSession>>;
        /// Opens a [`ChannelName`](crate::ChannelName).
        [1] fn open_session(&self, channel_name: u32) -> Result<Object<dyn IChannelSession>>;
        /// Opens a [`DeviceCode`](ams_dd::DeviceCode).
        [2, V6_0_0..] fn open_session2(
            &self,
            device_code: u32,
        ) -> Result<Object<dyn IChannelSession>>;
    }
}

interface! {
    /// An open channel. Periods are nanoseconds.
    pub trait IChannelSession(0xAC0A_18F9) => ChannelSessionClient {
        [0] fn set_period(&self, period: i64) -> Result;
        [1] fn get_period(&self) -> Result<i64>;
        [2, ..=V13_2_1] fn set_duty(&self, duty: i32) -> Result;
        [3, ..=V13_2_1] fn get_duty(&self) -> Result<i32>;
        [4] fn set_enabled(&self, enabled: bool) -> Result;
        [5] fn get_enabled(&self) -> Result<bool>;
        [6, V6_0_0..] fn set_scale(&self, scale: f64) -> Result;
        [7, V6_0_0..] fn get_scale(&self) -> Result<f64>;
    }
}
