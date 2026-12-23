// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client of the service that owns the channels.

use ams_common::TargetFirmware;
use ams_dd::DeviceCode;
use ams_os::target_firmware;
use ams_results::{ddsf, sf};
use ams_sf::{Result, Session};
use ams_util::TimeSpan;

use crate::{Channel, ChannelName, ChannelSessionClient, ManagerClient};

/// The connection to the service.
#[derive(Debug)]
pub struct Client(ManagerClient<Session>);

impl Client {
    /// Uses a session of `pwm`.
    #[doc(alias = "InitializeWith")]
    pub fn new(session: Session) -> Self {
        Self(session.into())
    }

    #[doc(alias = "OpenSession")]
    pub fn open_channel(&self, code: DeviceCode) -> Result<ChannelSession> {
        let session = if target_firmware() >= TargetFirmware::V6_0_0 {
            self.0.open_session2(code.value())?
        } else {
            let name = ChannelName::from_device_code(code).ok_or(ddsf::DEVICE_CODE_NOT_FOUND)?;
            self.0.open_session(name as u32)?
        };
        session
            .map(ChannelSession)
            .ok_or(sf::PRECONDITION_VIOLATION)
    }
}

/// An open channel of a [`Client`].
#[derive(Debug)]
pub struct ChannelSession(ChannelSessionClient<Session>);

/// The service has scales since 6.0.0, and duties until 13.2.1.
impl Channel for ChannelSession {
    fn period(&self) -> Result<TimeSpan> {
        Ok(TimeSpan::from_nanos(self.0.get_period()?))
    }

    fn set_period(&self, period: TimeSpan) -> Result {
        self.0.set_period(period.as_nanos())
    }

    fn duty(&self) -> Result<i32> {
        self.0.get_duty()
    }

    fn set_duty(&self, duty: i32) -> Result {
        self.0.set_duty(duty)
    }

    fn is_enabled(&self) -> Result<bool> {
        self.0.get_enabled()
    }

    fn set_enabled(&self, is_enabled: bool) -> Result {
        self.0.set_enabled(is_enabled)
    }

    fn scale(&self) -> Result<f64> {
        self.0.get_scale()
    }

    fn set_scale(&self, percent: f64) -> Result {
        self.0.set_scale(percent)
    }
}
