// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Dates and the clocks of the console.
//!
//! [`CalendarTime`] converts between dates and [`PosixTime`] in UTC. [`Clocks`] asks the time
//! service of the system:
//!
//! ```no_run
//! use ams_sm::ServiceManager;
//! use ams_time::{CalendarTime, Clocks, ServiceType, SystemClock};
//!
//! let services = ServiceManager::open()?;
//! let clocks = Clocks::open(&services, ServiceType::System)?;
//! let now = CalendarTime::from_posix_utc(clocks.current_time(SystemClock::User)?);
//! # Ok::<(), ams_results::Error>(())
//! ```

#![no_std]
#![deny(unsafe_code)]

mod calendar;
mod clocks;
mod interface;
#[allow(unsafe_code)]
mod shared;

pub use calendar::{CalendarTime, PosixTime};
pub use clocks::{Clocks, ServiceType, SystemClock};
pub use interface::{
    IStaticService, ISteadyClock, ISystemClock, StaticServiceClient, SteadyClockClient,
    SteadyClockTimePoint, SystemClockClient,
};
