// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ffi::CStr;

use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_os::{ClearMode, KernelEvent, target_firmware};
use ams_pm::ProcessEventInfo;
use ams_results::{Result, sf, svc};
use ams_sf::{Session, TargetFirmware, TipcSession};
use ams_sm::{ServiceManager, ServiceName};

use crate::{LaunchFlags, ProgramLaunchProperty, SnapShotDumpType, cmif, tipc};

/// Calls a command that both protocols have.
macro_rules! call {
    ($self:ident.$method:ident($($argument:expr),*)) => {
        match $self {
            Self::Cmif(client) => client.$method($($argument),*),
            Self::Tipc(client) => client.$method($($argument),*),
        }
    };
}

/// A session of `pgl`, which starts programs. The service exists since 10.0.0.
#[derive(Debug)]
pub enum Shell {
    /// Before 12.0.0.
    Cmif(cmif::ShellInterfaceClient<Session>),
    Tipc(tipc::ShellInterfaceClient<TipcSession>),
}

impl Shell {
    #[doc(alias = "Initialize")]
    pub fn open(services: &ServiceManager) -> Result<Self> {
        let session = services.get_service(ServiceName::new("pgl"))?;
        Ok(match target_firmware() >= TargetFirmware::V12_0_0 {
            true => Self::Tipc(TipcSession::new(session).into()),
            false => Self::Cmif(Session::new(session)?.into()),
        })
    }

    /// Starts a program and returns the ID of its process.
    ///
    /// `process_flags` are the bits of [`ams_pm::LaunchFlags`].
    pub fn launch_program(
        &self,
        location: ProgramLocation,
        process_flags: u32,
        flags: LaunchFlags,
    ) -> Result<u64> {
        call!(self.launch_program(location, process_flags, flags))
    }

    pub fn terminate_process(&self, process_id: u64) -> Result {
        call!(self.terminate_process(process_id))
    }

    /// Starts a program from a file on a computer.
    pub fn launch_program_from_host(&self, content_path: &CStr, process_flags: u32) -> Result<u64> {
        let path = content_path.to_bytes_with_nul();
        call!(self.launch_program_from_host(path, process_flags))
    }

    #[doc(alias("GetProgramLaunchPropertyFromHost", "GetHostProgramLaunchProperty"))]
    pub fn host_program_launch_property(
        &self,
        content_path: &CStr,
    ) -> Result<ProgramLaunchProperty> {
        let path = content_path.to_bytes_with_nul();
        call!(self.get_program_launch_property_from_host(path))
    }

    #[doc(alias = "GetRunningApplicationProcessId")]
    pub fn running_application_process_id(&self) -> Result<u64> {
        call!(self.get_running_application_process_id())
    }

    pub fn boost_system_memory_resource_limit(&self, size: u64) -> Result {
        call!(self.boost_system_memory_resource_limit(size))
    }

    pub fn is_running_process(&self, process_id: u64) -> Result<bool> {
        call!(self.is_running_process(process_id))
    }

    pub fn enable_application_crash_report(&self, is_enabled: bool) -> Result {
        call!(self.enable_application_crash_report(is_enabled))
    }

    pub fn is_application_crash_report_enabled(&self) -> Result<bool> {
        call!(self.is_application_crash_report_enabled())
    }

    pub fn enable_application_all_thread_dump_on_crash(&self, is_enabled: bool) -> Result {
        call!(self.enable_application_all_thread_dump_on_crash(is_enabled))
    }

    /// Only exists since 19.0.0.
    #[doc(alias = "GetProcessId")]
    pub fn process_id(&self, program_id: ProgramId) -> Result<u64> {
        match self {
            Self::Cmif(_) => Err(sf::cmif::UNKNOWN_COMMAND_ID),
            Self::Tipc(client) => client.get_process_id(program_id),
        }
    }

    /// Only exists before 12.0.0.
    pub fn trigger_snap_shot_dumper(&self, argument: &CStr, dump_type: SnapShotDumpType) -> Result {
        match self {
            Self::Cmif(client) => {
                client.trigger_snap_shot_dumper(dump_type, argument.to_bytes_with_nul())
            }
            Self::Tipc(_) => Err(sf::cmif::UNKNOWN_COMMAND_ID),
        }
    }

    /// Turns the crash reports of one process on or off. Only exists since 23.0.0.
    #[doc(alias = "EnableApplicationCrashReport2")]
    pub fn enable_process_crash_report(&self, process_id: u64, is_enabled: bool) -> Result {
        match self {
            Self::Cmif(_) => Err(sf::cmif::UNKNOWN_COMMAND_ID),
            Self::Tipc(client) => client.enable_process_crash_report(process_id, is_enabled),
        }
    }

    pub fn create_shell_event(&self) -> Result<EventObserver> {
        Ok(match self {
            Self::Cmif(client) => {
                let observer = client.create_shell_event()?;
                EventObserver::Cmif(observer.ok_or(svc::INVALID_HANDLE)?)
            }
            Self::Tipc(client) => {
                let session = client.create_shell_event()?.ok_or(svc::INVALID_HANDLE)?;
                EventObserver::Tipc(TipcSession::new(session).into())
            }
        })
    }
}

/// Gets every event of the processes that `pgl` started.
#[derive(Debug)]
pub enum EventObserver {
    /// Before 12.0.0.
    Cmif(cmif::EventObserverClient<Session>),
    Tipc(tipc::EventObserverClient<TipcSession>),
}

impl EventObserver {
    /// Returns the event that is signaled for each [`Self::shell_event_info`].
    #[doc(alias = "GetShellEvent")]
    pub fn shell_event(&self) -> Result<KernelEvent> {
        let handle = call!(self.get_shell_event())?.ok_or(svc::INVALID_HANDLE)?;
        Ok(KernelEvent::from_handles(
            Some(handle),
            None,
            ClearMode::Auto,
        ))
    }

    /// Returns the next event, or [`NOT_AVAILABLE`](ams_results::pgl::NOT_AVAILABLE).
    #[doc(alias = "GetShellEventInfo")]
    pub fn shell_event_info(&self) -> Result<ProcessEventInfo> {
        call!(self.get_shell_event_info())
    }
}
