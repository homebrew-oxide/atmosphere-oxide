// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{Object, OutCopyHandle, Result, interface};

interface! {
    /// The service itself, which opens pads.
    ///
    /// A `pad_name` is a [`PadName`](crate::PadName), a `device_code` a
    /// [`DeviceCode`](ams_dd::DeviceCode) and an `access_mode` has the bits of
    /// [`AccessMode`](ams_ddsf::AccessMode).
    pub trait IManager(0xD219_501E) => ManagerClient {
        [0] fn open_session_for_dev_deprecated(
            &self,
            pad_descriptor: i32,
        ) -> Result<Object<dyn IPadSession>>;
        [1] fn open_session_deprecated(&self, pad_name: u32) -> Result<Object<dyn IPadSession>>;
        [2] fn open_session_for_test_deprecated(
            &self,
            pad_name: u32,
        ) -> Result<Object<dyn IPadSession>>;
        [3, V1_0_0..=V6_2_0] fn is_wake_event_active_deprecated(
            &self,
            pad_name: u32,
        ) -> Result<bool>;
        /// Returns one bit for each pad name.
        [4, V1_0_0..=V6_2_0] fn get_wake_event_active_flag_set_deprecated(
            &self,
        ) -> Result<[u64; 2]>;
        [5, V1_0_0..=V6_2_0] fn set_wake_event_active_flag_set_for_debug_deprecated(
            &self,
            pad_name: u32,
            is_enabled: bool,
        ) -> Result;
        /// Takes a [`WakePinDebugMode`](crate::WakePinDebugMode).
        [6] fn set_wake_pin_debug_mode(&self, mode: i32) -> Result;
        [7, V5_0_0..] fn open_session(
            &self,
            device_code: u32,
            access_mode: u32,
        ) -> Result<Object<dyn IPadSession>>;
        [8, V5_0_0..] fn is_wake_event_active(&self, device_code: u32) -> Result<bool>;
        [9, V5_0_0..] fn set_wake_event_active_flag_set_for_debug(
            &self,
            device_code: u32,
            is_enabled: bool,
        ) -> Result;
        [10, V6_0_0..] fn dump_state_for_debug(&self, arg0: u32, arg1: u32) -> Result;
    }
}

interface! {
    /// An open pad. The numbers are those of [`Direction`](crate::Direction), [`Value`](crate::Value),
    /// [`InterruptMode`](crate::InterruptMode) and [`InterruptStatus`](crate::InterruptStatus).
    pub trait IPadSession(0x7448_A8A7) => PadSessionClient {
        [0] fn set_direction_deprecated(&self, direction: u32) -> Result;
        [1] fn get_direction(&self) -> Result<u32>;
        [2] fn set_interrupt_mode(&self, mode: u32) -> Result;
        [3] fn get_interrupt_mode(&self) -> Result<u32>;
        [4] fn set_interrupt_enable(&self, enable: bool) -> Result;
        [5] fn get_interrupt_enable(&self) -> Result<bool>;
        [6, V1_0_0..=V16_1_0] fn get_interrupt_status(&self) -> Result<u32>;
        [7, V1_0_0..=V16_1_0] fn clear_interrupt_status(&self) -> Result;
        [8] fn set_value(&self, value: u32) -> Result;
        [9] fn get_value(&self) -> Result<u32>;
        /// Returns the event of the interrupt.
        [10] fn bind_interrupt(&self) -> Result<OutCopyHandle>;
        [11] fn unbind_interrupt(&self) -> Result;
        [12] fn set_debounce_enabled(&self, enable: bool) -> Result;
        [13] fn get_debounce_enabled(&self) -> Result<bool>;
        /// Takes milliseconds.
        [14] fn set_debounce_time(&self, ms: i32) -> Result;
        [15] fn get_debounce_time(&self) -> Result<i32>;
        [16, V4_0_0..] fn set_value_for_sleep_state(&self, value: u32) -> Result;
        [17, V6_0_0..] fn get_max_debounce_time(&self) -> Result<u32>;
        [18, V12_0_0..] fn set_direction_input(&self) -> Result;
        [19, V12_0_0..] fn set_direction_output(&self, value: u32) -> Result;
        [20, V23_0_0..] fn set_unknown_enabled(&self, enable: bool) -> Result;
        [21, V23_0_0..] fn get_unknown_enabled(&self) -> Result<bool>;
    }
}
