// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client of the service that owns the pads.

use core::sync::atomic::{AtomicBool, Ordering};

use ams_common::TargetFirmware;
use ams_dd::DeviceCode;
use ams_ddsf::AccessMode;
use ams_os::{ClearMode, KernelEvent, expect_success, target_firmware};
use ams_results::{ddsf, gpio, sf};
use ams_sf::{Result, Session};

use crate::{
    Direction, InterruptMode, InterruptStatus, ManagerClient, Pad, PadName, PadSessionClient, Value,
};

/// The connection to the service.
#[derive(Debug)]
pub struct Client(ManagerClient<Session>);

impl Client {
    /// Uses a session of `gpio`.
    #[doc(alias = "InitializeWith")]
    pub fn new(session: Session) -> Self {
        Self(session.into())
    }

    /// Opens a pad to read and write it.
    #[doc(alias = "OpenSession")]
    pub fn open_pad(&self, code: DeviceCode) -> Result<PadSession> {
        let session = if target_firmware() >= TargetFirmware::V7_0_0 {
            self.0
                .open_session(code.value(), AccessMode::READ_WRITE.bits())?
        } else {
            self.0.open_session_deprecated(pad_name(code)?)?
        };
        Ok(PadSession {
            session: session.ok_or(sf::PRECONDITION_VIOLATION)?,
            is_interrupt_bound: AtomicBool::new(false),
        })
    }

    /// Returns whether this pad woke the console up.
    #[doc(alias = "IsWakeEventActive")]
    pub fn is_wake_event_active(&self, code: DeviceCode) -> Result<bool> {
        if target_firmware() >= TargetFirmware::V7_0_0 {
            self.0.is_wake_event_active(code.value())
        } else {
            self.0.is_wake_event_active_deprecated(pad_name(code)?)
        }
    }
}

fn pad_name(code: DeviceCode) -> Result<u32> {
    let name = PadName::from_device_code(code).ok_or(ddsf::DEVICE_CODE_NOT_FOUND)?;
    Ok(name as u32)
}

/// An open pad of a [`Client`]. Dropping it unbinds the interrupt.
#[derive(Debug)]
pub struct PadSession {
    session: PadSessionClient<Session>,
    is_interrupt_bound: AtomicBool,
}

impl PadSession {
    #[doc(alias = "GetInterruptMode")]
    pub fn interrupt_mode(&self) -> Result<InterruptMode> {
        InterruptMode::from_raw(self.session.get_interrupt_mode()?).ok_or(gpio::INVALID_ARGUMENT)
    }

    #[doc(alias = "SetInterruptMode")]
    pub fn set_interrupt_mode(&self, mode: InterruptMode) -> Result {
        self.session.set_interrupt_mode(mode as u32)
    }

    #[doc(alias = "GetInterruptEnable")]
    pub fn is_interrupt_enabled(&self) -> Result<bool> {
        self.session.get_interrupt_enable()
    }

    #[doc(alias = "SetInterruptEnable")]
    pub fn set_interrupt_enabled(&self, is_enabled: bool) -> Result {
        self.session.set_interrupt_enable(is_enabled)
    }

    /// The service has this until 16.1.0.
    #[doc(alias = "GetInterruptStatus")]
    pub fn interrupt_status(&self) -> Result<InterruptStatus> {
        InterruptStatus::from_raw(self.session.get_interrupt_status()?)
            .ok_or(gpio::INVALID_ARGUMENT)
    }

    /// The service has this until 16.1.0.
    #[doc(alias = "ClearInterruptStatus")]
    pub fn clear_interrupt_status(&self) -> Result {
        self.session.clear_interrupt_status()
    }

    /// Returns an event that the interrupt signals. It stays signaled until someone clears it.
    #[doc(alias = "BindInterrupt")]
    pub fn bind_interrupt(&self) -> Result<KernelEvent> {
        let handle = self.session.bind_interrupt()?;
        self.is_interrupt_bound.store(true, Ordering::Relaxed);
        let readable = handle.ok_or(sf::PRECONDITION_VIOLATION)?;
        Ok(KernelEvent::from_handles(
            Some(readable),
            None,
            ClearMode::Manual,
        ))
    }

    /// Ends what [`Self::bind_interrupt`] started.
    #[doc(alias = "UnbindInterrupt")]
    pub fn unbind_interrupt(&self, event: KernelEvent) -> Result {
        self.session.unbind_interrupt()?;
        self.is_interrupt_bound.store(false, Ordering::Relaxed);
        drop(event);
        Ok(())
    }

    /// Returns the time in milliseconds for which a level has to stay to count.
    #[doc(alias = "GetDebounceTime")]
    pub fn debounce_time(&self) -> Result<i32> {
        self.session.get_debounce_time()
    }

    #[doc(alias = "SetDebounceTime")]
    pub fn set_debounce_time(&self, milliseconds: i32) -> Result {
        self.session.set_debounce_time(milliseconds)
    }

    #[doc(alias = "GetDebounceEnabled")]
    pub fn is_debounce_enabled(&self) -> Result<bool> {
        self.session.get_debounce_enabled()
    }

    #[doc(alias = "SetDebounceEnabled")]
    pub fn set_debounce_enabled(&self, is_enabled: bool) -> Result {
        self.session.set_debounce_enabled(is_enabled)
    }
}

/// Fails with [`INVALID_ARGUMENT`](gpio::INVALID_ARGUMENT) if the service returns an unknown number.
impl Pad for PadSession {
    fn direction(&self) -> Result<Direction> {
        Direction::from_raw(self.session.get_direction()?).ok_or(gpio::INVALID_ARGUMENT)
    }

    fn set_direction(&self, direction: Direction) -> Result {
        self.session.set_direction_deprecated(direction as u32)
    }

    fn value(&self) -> Result<Value> {
        Value::from_raw(self.session.get_value()?).ok_or(gpio::INVALID_ARGUMENT)
    }

    fn set_value(&self, value: Value) -> Result {
        self.session.set_value(value as u32)
    }
}

impl Drop for PadSession {
    fn drop(&mut self) {
        if *self.is_interrupt_bound.get_mut() {
            expect_success(self.session.unbind_interrupt());
        }
    }
}
