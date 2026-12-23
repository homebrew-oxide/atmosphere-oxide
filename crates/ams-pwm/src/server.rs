// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service that shares the channels of a [driver](crate::driver) with other programs.

use core::fmt;

use ams_dd::DeviceCode;
use ams_results::{ddsf, sf};
use ams_sf::{Object, ObjectPool, Result};
use ams_util::TimeSpan;

use crate::{Channel, ChannelName, IChannelSession, IManager};

/// The object of the service.
#[doc(alias = "ManagerImpl")]
pub struct Manager<C: 'static, const N: usize> {
    open_channel: fn(DeviceCode) -> Result<C>,
    sessions: &'static ObjectPool<ServedChannel<C>, N>,
}

impl<C, const N: usize> Manager<C, N> {
    /// `open_channel` is usually [`Driver::open_channel`](crate::driver::Driver::open_channel) of a
    /// `static` driver. The pool has the channels that clients opened.
    pub const fn new(
        open_channel: fn(DeviceCode) -> Result<C>,
        sessions: &'static ObjectPool<ServedChannel<C>, N>,
    ) -> Self {
        Self {
            open_channel,
            sessions,
        }
    }
}

impl<C, const N: usize> fmt::Debug for Manager<C, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Manager").finish_non_exhaustive()
    }
}

impl<C: Channel + Send + Sync, const N: usize> IManager for Manager<C, N> {
    /// Fails with [`NOT_SUPPORTED`](sf::NOT_SUPPORTED), because upstream does not have it either.
    fn open_session_for_dev(&self, _channel: i32) -> Result<Object<dyn IChannelSession>> {
        Err(sf::NOT_SUPPORTED)
    }

    fn open_session(&self, channel_name: u32) -> Result<Object<dyn IChannelSession>> {
        let code = ChannelName::from_raw(channel_name)
            .and_then(ChannelName::device_code)
            .ok_or(ddsf::DEVICE_CODE_NOT_FOUND)?;
        self.open_session2(code.value())
    }

    fn open_session2(&self, device_code: u32) -> Result<Object<dyn IChannelSession>> {
        let channel = (self.open_channel)(DeviceCode::new(device_code))?;
        self.sessions
            .insert(ServedChannel(channel))
            .ok_or(ddsf::OUT_OF_RESOURCE)
    }
}

/// A channel that a client has open.
#[derive(Debug)]
#[doc(alias = "ChannelSessionImpl")]
pub struct ServedChannel<C>(C);

impl<C: Channel + Send + Sync + 'static> IChannelSession for ServedChannel<C> {
    fn set_period(&self, period: i64) -> Result {
        self.0.set_period(TimeSpan::from_nanos(period))
    }

    fn get_period(&self) -> Result<i64> {
        Ok(self.0.period()?.as_nanos())
    }

    fn set_duty(&self, duty: i32) -> Result {
        self.0.set_duty(duty)
    }

    fn get_duty(&self) -> Result<i32> {
        self.0.duty()
    }

    fn set_enabled(&self, enabled: bool) -> Result {
        self.0.set_enabled(enabled)
    }

    fn get_enabled(&self) -> Result<bool> {
        self.0.is_enabled()
    }

    fn set_scale(&self, scale: f64) -> Result {
        self.0.set_scale(scale)
    }

    fn get_scale(&self) -> Result<f64> {
        self.0.scale()
    }
}
