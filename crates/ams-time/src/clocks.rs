// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::num::NonZeroU32;

use ams_os::{SharedMemory, system_tick, target_firmware, tick_to_time_span};
use ams_results::{Error, Result, svc};
use ams_sf::{Session, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};
use ams_svc_user::MemoryPermission;
use ams_util::TimeSpan;
use bytemuck::{Pod, Zeroable};

use crate::PosixTime;
use crate::interface::{
    StaticServiceClient, SteadyClockClient, SteadyClockTimePoint, SystemClockClient,
};

/// How much a program may do with the time service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceType {
    #[doc(alias = "Initialize")]
    User,
    Menu,
    #[doc(alias = "InitializeForSystem")]
    System,
    /// \[9.0.0+\]
    Repair,
    /// The same as [`Self::User`] before 9.0.0.
    #[doc(alias = "InitializeForSystemUser")]
    SystemUser,
}

impl ServiceType {
    fn name(self) -> ServiceName {
        ServiceName::new(match self {
            Self::User => "time:u",
            Self::Menu => "time:a",
            Self::System => "time:s",
            Self::Repair => "time:r",
            Self::SystemUser if target_firmware() >= TargetFirmware::V9_0_0 => "time:su",
            Self::SystemUser => "time:u",
        })
    }
}

/// A clock with the date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemClock {
    /// The time that the user set.
    #[doc(alias = "StandardUserSystemClock")]
    User,
    /// The time from the internet. It fails if the console never got one.
    #[doc(alias = "StandardNetworkSystemClock")]
    Network,
    /// The time that the user set, without corrections from the internet. The same as
    /// [`Self::User`] since 6.0.0.
    #[doc(alias = "StandardLocalSystemClock")]
    Local,
}

/// The clock did not get a time since the steady clock started.
const CLOCK_IS_NOT_SET: Error = match NonZeroU32::new(116 | 102 << 9) {
    Some(raw) => Error::from_raw(raw),
    None => unreachable!(),
};

const SHARED_MEMORY_SIZE: usize = 0x1000;

/// Where the values are in the shared memory.
const STEADY_CLOCK: usize = 0;
const USER_CLOCK: usize = 0x38;
const NETWORK_CLOCK: usize = 0x80;

/// The difference to the steady clock.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct SystemClockContext {
    offset: i64,
    time_point: SteadyClockTimePoint,
}

#[derive(Debug)]
enum Source {
    /// \[6.0.0+\] No request is necessary.
    Memory(SharedMemory),
    Sessions {
        user: SystemClockClient<Session>,
        network: SystemClockClient<Session>,
        local: SystemClockClient<Session>,
    },
}

/// The clocks of the time service.
#[derive(Debug)]
pub struct Clocks {
    source: Source,
    steady: SteadyClockClient<Session>,
}

impl Clocks {
    /// Connects to the time service. Waits until it exists.
    #[doc(alias("Initialize", "Finalize"))]
    pub fn open(services: &ServiceManager, service: ServiceType) -> Result<Self> {
        Self::from_session(Session::new(services.get_service(service.name())?)?)
    }

    /// Uses a session of the service that is already open.
    pub fn from_session(session: Session) -> Result<Self> {
        let service = StaticServiceClient::from(session);
        let source = if target_firmware() >= TargetFirmware::V6_0_0 {
            let memory = service.shared_memory()?.ok_or(svc::INVALID_HANDLE)?;
            let mut memory = SharedMemory::from_handle(memory, SHARED_MEMORY_SIZE);
            memory.map(MemoryPermission::READ)?;
            Source::Memory(memory)
        } else {
            Source::Sessions {
                user: service.user_system_clock()?.ok_or(svc::INVALID_HANDLE)?,
                network: service.network_system_clock()?.ok_or(svc::INVALID_HANDLE)?,
                local: service.local_system_clock()?.ok_or(svc::INVALID_HANDLE)?,
            }
        };
        Ok(Self {
            source,
            steady: service.steady_clock()?.ok_or(svc::INVALID_HANDLE)?,
        })
    }

    #[doc(alias = "GetCurrentTime")]
    pub fn current_time(&self, clock: SystemClock) -> Result<PosixTime> {
        match (&self.source, clock) {
            (Source::Sessions { user, .. }, SystemClock::User) => user.current_time(),
            (Source::Sessions { network, .. }, SystemClock::Network) => network.current_time(),
            (Source::Sessions { local, .. }, SystemClock::Local) => local.current_time(),
            (Source::Memory(memory), _) => {
                let offset = match clock {
                    SystemClock::User | SystemClock::Local => USER_CLOCK,
                    SystemClock::Network => NETWORK_CLOCK,
                };
                let steady = steady_time_point(memory);
                let context: SystemClockContext = memory.read_versioned(offset);
                if context.time_point.source_id != steady.source_id {
                    return Err(CLOCK_IS_NOT_SET);
                }
                Ok(PosixTime(context.offset.wrapping_add(steady.value)))
            }
        }
    }

    /// Returns the time of the clock that only goes forward.
    #[doc(alias("GetStandardSteadyClockCurrentTimePoint", "GetCurrentTimePoint"))]
    pub fn steady_time_point(&self) -> Result<SteadyClockTimePoint> {
        match &self.source {
            Source::Memory(memory) => Ok(steady_time_point(memory)),
            Source::Sessions { .. } => self.steady.current_time_point(),
        }
    }

    /// \[3.0.0+\] Returns how much was added to the steady clock.
    #[doc(alias = "GetStandardSteadyClockInternalOffset")]
    pub fn steady_clock_internal_offset(&self) -> Result<TimeSpan> {
        self.steady.internal_offset().map(TimeSpan::from_nanos)
    }
}

/// The memory has the nanoseconds at the start of the console.
fn steady_time_point(memory: &SharedMemory) -> SteadyClockTimePoint {
    let base: SteadyClockTimePoint = memory.read_versioned(STEADY_CLOCK);
    let since_start = tick_to_time_span(system_tick()).as_nanos();
    let nanos = base.value.wrapping_add(since_start);
    SteadyClockTimePoint {
        value: TimeSpan::from_nanos(nanos).as_secs(),
        ..base
    }
}
