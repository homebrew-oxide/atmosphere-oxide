// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service that shares the pads of a [driver](crate::driver) with other programs.

use core::fmt;

use ams_dd::DeviceCode;
use ams_ddsf::AccessMode;
use ams_results::{ddsf, gpio, sf};
use ams_sf::{Object, ObjectPool, OutCopyHandle, Result};

use crate::{Direction, IManager, IPadSession, Pad, PadName, Value};

macro_rules! not_supported {
    ($(fn $name:ident($($argument:ty),*) -> $result:ty;)+) => {
        $(
            fn $name(&self, $(_: $argument),*) -> $result {
                Err(sf::NOT_SUPPORTED)
            }
        )+
    };
}

/// The object of the service.
///
/// It can open pads and use their direction and value. The other commands, which upstream does not
/// have either, fail with [`NOT_SUPPORTED`](sf::NOT_SUPPORTED).
#[doc(alias = "ManagerImpl")]
pub struct Manager<P: 'static, const N: usize> {
    open_pad: fn(DeviceCode, AccessMode) -> Result<P>,
    sessions: &'static ObjectPool<ServedPad<P>, N>,
}

impl<P, const N: usize> Manager<P, N> {
    /// `open_pad` is usually [`Driver::open_pad`](crate::driver::Driver::open_pad) of a `static`
    /// driver. The pool has the pads that clients opened.
    pub const fn new(
        open_pad: fn(DeviceCode, AccessMode) -> Result<P>,
        sessions: &'static ObjectPool<ServedPad<P>, N>,
    ) -> Self {
        Self { open_pad, sessions }
    }
}

impl<P, const N: usize> fmt::Debug for Manager<P, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Manager").finish_non_exhaustive()
    }
}

impl<P: Pad + Send + Sync, const N: usize> IManager for Manager<P, N> {
    fn open_session_deprecated(&self, pad_name: u32) -> Result<Object<dyn IPadSession>> {
        let name = PadName::from_raw(pad_name).ok_or(ddsf::DEVICE_CODE_NOT_FOUND)?;
        self.open_session(name.device_code().value(), AccessMode::READ_WRITE.bits())
    }

    fn open_session(&self, device_code: u32, access_mode: u32) -> Result<Object<dyn IPadSession>> {
        let access_mode = AccessMode::from_bits_retain(access_mode);
        let pad = (self.open_pad)(DeviceCode::new(device_code), access_mode)?;
        self.sessions
            .insert(ServedPad(pad))
            .ok_or(ddsf::OUT_OF_RESOURCE)
    }

    not_supported! {
        fn open_session_for_dev_deprecated(i32) -> Result<Object<dyn IPadSession>>;
        fn open_session_for_test_deprecated(u32) -> Result<Object<dyn IPadSession>>;
        fn is_wake_event_active_deprecated(u32) -> Result<bool>;
        fn get_wake_event_active_flag_set_deprecated() -> Result<[u64; 2]>;
        fn set_wake_event_active_flag_set_for_debug_deprecated(u32, bool) -> Result;
        fn set_wake_pin_debug_mode(i32) -> Result;
        fn is_wake_event_active(u32) -> Result<bool>;
        fn set_wake_event_active_flag_set_for_debug(u32, bool) -> Result;
        fn dump_state_for_debug(u32, u32) -> Result;
    }
}

/// A pad that a client has open.
#[derive(Debug)]
#[doc(alias = "PadSessionImpl")]
pub struct ServedPad<P>(P);

impl<P: Pad + Send + Sync + 'static> IPadSession for ServedPad<P> {
    fn set_direction_deprecated(&self, direction: u32) -> Result {
        let direction = Direction::from_raw(direction).ok_or(gpio::INVALID_ARGUMENT)?;
        self.0.set_direction(direction)
    }

    fn get_direction(&self) -> Result<u32> {
        Ok(self.0.direction()? as u32)
    }

    fn set_value(&self, value: u32) -> Result {
        let value = Value::from_raw(value).ok_or(gpio::INVALID_ARGUMENT)?;
        self.0.set_value(value)
    }

    fn get_value(&self) -> Result<u32> {
        Ok(self.0.value()? as u32)
    }

    not_supported! {
        fn set_interrupt_mode(u32) -> Result;
        fn get_interrupt_mode() -> Result<u32>;
        fn set_interrupt_enable(bool) -> Result;
        fn get_interrupt_enable() -> Result<bool>;
        fn get_interrupt_status() -> Result<u32>;
        fn clear_interrupt_status() -> Result;
        fn bind_interrupt() -> Result<OutCopyHandle>;
        fn unbind_interrupt() -> Result;
        fn set_debounce_enabled(bool) -> Result;
        fn get_debounce_enabled() -> Result<bool>;
        fn set_debounce_time(i32) -> Result;
        fn get_debounce_time() -> Result<i32>;
        fn set_value_for_sleep_state(u32) -> Result;
        fn get_max_debounce_time() -> Result<u32>;
        fn set_direction_input() -> Result;
        fn set_direction_output(u32) -> Result;
        fn set_unknown_enabled(bool) -> Result;
        fn get_unknown_enabled() -> Result<bool>;
    }
}
