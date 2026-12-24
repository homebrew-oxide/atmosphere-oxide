// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Result, time};
use ams_sf::{Object, OutCopyHandle, interface, values};
use bytemuck::{Pod, Zeroable};

use crate::PosixTime;

/// Seconds that a steady clock counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct SteadyClockTimePoint {
    pub value: i64,
    /// Another ID means that the clock started again, so the values cannot be compared.
    pub source_id: [u8; 16],
}

const _: () = assert!(size_of::<SteadyClockTimePoint>() == 0x18);

impl SteadyClockTimePoint {
    /// Returns the seconds from another time point to this one.
    #[doc(alias("GetElapsedSecondsBetween", "GetSpanBetween"))]
    pub fn seconds_since(&self, from: &Self) -> Result<i64> {
        if self.source_id != from.source_id {
            return Err(time::NOT_COMPARABLE);
        }
        self.value.checked_sub(from.value).ok_or(time::OVERFLOWED)
    }
}

values!(PosixTime, SteadyClockTimePoint);

interface! {
    pub trait ISystemClock(0) => SystemClockClient {
        [0] fn current_time(&self) -> Result<PosixTime>;
    }
}

interface! {
    pub trait ISteadyClock(0) => SteadyClockClient {
        [0] fn current_time_point(&self) -> Result<SteadyClockTimePoint>;
        /// Returns nanoseconds.
        [200, V3_0_0..] fn internal_offset(&self) -> Result<i64>;
    }
}

interface! {
    /// The time service. Only the commands that system modules of Atmosphere need are here.
    pub trait IStaticService(0) => StaticServiceClient {
        [0] fn user_system_clock(&self) -> Result<Object<dyn ISystemClock>>;
        [1] fn network_system_clock(&self) -> Result<Object<dyn ISystemClock>>;
        [2] fn steady_clock(&self) -> Result<Object<dyn ISteadyClock>>;
        [4] fn local_system_clock(&self) -> Result<Object<dyn ISystemClock>>;
        [20, V6_0_0..] fn shared_memory(&self) -> Result<OutCopyHandle>;
    }
}
