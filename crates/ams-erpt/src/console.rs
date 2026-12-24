// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_err::{ContextDescriptor, ErrorContexts, PulledContext};
use ams_os::target_firmware;
use ams_results::{Error, Result, erpt};
use ams_sf::TargetFirmware;
use ams_sm::ServiceManager;
use ams_spl::Random;
use ams_svc::LimitableResource;
use ams_time::{Clocks, PosixTime, ServiceType, SteadyClockTimePoint, SystemClock};
use ams_util::TimeSpan;

use crate::{Platform, Storages};

/// The services of the console that the server uses.
pub struct Console<S> {
    storages: S,
    clocks: Clocks,
    random: Random,
    error_contexts: Option<ErrorContexts>,
}

impl<S: Storages> Console<S> {
    /// Opens sessions of all services except for the ones of `storages`.
    pub fn open(services: &ServiceManager, storages: S) -> Result<Self> {
        let error_contexts = (target_firmware() >= TargetFirmware::V11_0_0)
            .then(|| ErrorContexts::open(services))
            .transpose()?;
        Ok(Self {
            storages,
            clocks: Clocks::open(services, ServiceType::System)?,
            random: Random::open(services)?,
            error_contexts,
        })
    }
}

impl<S: Storages> Platform for Console<S> {
    fn storages(&self) -> &dyn Storages {
        &self.storages
    }

    fn user_time(&self) -> Result<PosixTime> {
        self.clocks.current_time(SystemClock::User)
    }

    fn network_time(&self) -> Result<PosixTime> {
        self.clocks.current_time(SystemClock::Network)
    }

    fn steady_time_point(&self) -> Result<SteadyClockTimePoint> {
        self.clocks.steady_time_point()
    }

    fn steady_clock_internal_offset(&self) -> Result<TimeSpan> {
        self.clocks.steady_clock_internal_offset()
    }

    fn fill_random(&self, buffer: &mut [u8]) {
        self.random.fill(buffer).expect("no random numbers");
    }

    fn error_context(
        &self,
        descriptor: ContextDescriptor,
        error: Error,
        buffer: &mut [u8],
    ) -> Result<PulledContext> {
        let contexts = self.error_contexts.as_ref().ok_or(erpt::NOT_SUPPORTED)?;
        contexts.pull(descriptor, error, buffer)
    }

    #[cfg(target_os = "horizon")]
    #[allow(unsafe_code)]
    fn resource_use(&self, resource: LimitableResource) -> Result<(i64, i64)> {
        use ams_svc::{Handle, InfoType};
        use ams_svc_user::OwnedHandle;

        let handle = ams_svc_user::info(InfoType::RESOURCE_LIMIT, Handle::INVALID, 0)?;
        // SAFETY: The kernel made this handle for the call, and nobody else knows it.
        let limit = unsafe { OwnedHandle::from_raw(Handle(handle as u32)) };
        Ok((
            ams_svc_user::resource_limit_limit_value(limit.raw(), resource)?,
            ams_svc_user::resource_limit_peak_value(limit.raw(), resource)?,
        ))
    }

    /// The simulation has no limits.
    #[cfg(not(target_os = "horizon"))]
    fn resource_use(&self, _: LimitableResource) -> Result<(i64, i64)> {
        Err(erpt::NOT_SUPPORTED)
    }
}

impl<S> fmt::Debug for Console<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Console").finish_non_exhaustive()
    }
}
