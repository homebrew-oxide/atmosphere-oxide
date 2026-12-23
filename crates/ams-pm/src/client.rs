// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_os::{ClearMode, KernelEvent, target_firmware};
use ams_results::{Result, svc};
use ams_sf::{Session, TargetFirmware};
use ams_sm::{OverrideStatus, ServiceManager, ServiceName};
use ams_svc::LimitableResource;
use ams_svc_user::OwnedHandle;

use crate::interface::{
    BootModeInterfaceClient, DebugMonitorInterfaceClient, DeprecatedDebugMonitorInterfaceClient,
    DeprecatedShellInterfaceClient, InformationInterfaceClient, ShellInterfaceClient,
};
use crate::{BootMode, LaunchFlags, ProcessEventInfo, ResourceLimitGroup, ResourceLimitValue};

/// Before 5.0.0, most commands have other numbers.
fn is_deprecated() -> bool {
    target_firmware() < TargetFirmware::V5_0_0
}

fn event(handle: Option<OwnedHandle>) -> Result<KernelEvent> {
    let handle = handle.ok_or(svc::INVALID_HANDLE)?;
    Ok(KernelEvent::from_handles(
        Some(handle),
        None,
        ClearMode::Auto,
    ))
}

macro_rules! service {
    ($(#[$meta:meta])* $name:ident: $service:literal) => {
        $(#[$meta])*
        #[derive(Debug)]
        pub struct $name {
            session: Session,
        }

        impl $name {
            pub fn open(services: &ServiceManager) -> Result<Self> {
                let session = services.get_service(ServiceName::new($service))?;
                Session::new(session).map(Self::from_session)
            }

            /// Uses a session of the service that is already open.
            pub const fn from_session(session: Session) -> Self {
                Self { session }
            }
        }
    };
}

/// Calls a command that both interfaces have.
macro_rules! call {
    ($self:ident, $current:ident, $deprecated:ident, $method:ident($($argument:expr),*)) => {
        match is_deprecated() {
            false => $current::from(&$self.session).$method($($argument),*),
            true => $deprecated::from(&$self.session).$method($($argument),*),
        }
    };
}

service! {
    /// A session of `pm:shell`, which starts and ends processes.
    Shell: "pm:shell"
}

impl Shell {
    /// Starts a program and returns the ID of its process.
    pub fn launch_program(&self, location: ProgramLocation, flags: LaunchFlags) -> Result<u64> {
        call!(
            self,
            ShellInterfaceClient,
            DeprecatedShellInterfaceClient,
            launch_program(location, flags.value())
        )
    }

    pub fn terminate_process(&self, process_id: u64) -> Result {
        call!(
            self,
            ShellInterfaceClient,
            DeprecatedShellInterfaceClient,
            terminate_process(process_id)
        )
    }

    /// Returns the event that is signaled for each [`Self::process_event_info`].
    #[doc(alias = "GetProcessEventEvent")]
    pub fn process_event(&self) -> Result<KernelEvent> {
        event(call!(
            self,
            ShellInterfaceClient,
            DeprecatedShellInterfaceClient,
            get_process_event_handle()
        )?)
    }

    /// Returns the next event. It is [`ProcessEvent::NONE`](crate::ProcessEvent::NONE) if there is
    /// none.
    #[doc(alias = "GetProcessEventInfo")]
    pub fn process_event_info(&self) -> Result<ProcessEventInfo> {
        call!(
            self,
            ShellInterfaceClient,
            DeprecatedShellInterfaceClient,
            get_process_event_info()
        )
    }

    pub fn notify_boot_finished(&self) -> Result {
        call!(
            self,
            ShellInterfaceClient,
            DeprecatedShellInterfaceClient,
            notify_boot_finished()
        )
    }

    #[doc(alias = "GetApplicationProcessIdForShell")]
    pub fn application_process_id(&self) -> Result<u64> {
        call!(
            self,
            ShellInterfaceClient,
            DeprecatedShellInterfaceClient,
            get_application_process_id_for_shell()
        )
    }

    /// Moves memory from applications to the system. Only exists since 4.0.0.
    pub fn boost_system_memory_resource_limit(&self, size: u64) -> Result {
        call!(
            self,
            ShellInterfaceClient,
            DeprecatedShellInterfaceClient,
            boost_system_memory_resource_limit(size)
        )
    }

    /// Only exists since 5.0.0.
    pub fn boost_application_thread_resource_limit(&self) -> Result {
        ShellInterfaceClient::from(&self.session).boost_application_thread_resource_limit()
    }

    pub fn boost_system_thread_resource_limit(&self) -> Result {
        call!(
            self,
            ShellInterfaceClient,
            DeprecatedShellInterfaceClient,
            boost_system_thread_resource_limit()
        )
    }

    #[doc(alias = "GetProcessId")]
    pub fn process_id(&self, program_id: ProgramId) -> Result<u64> {
        call!(
            self,
            ShellInterfaceClient,
            DeprecatedShellInterfaceClient,
            get_process_id(program_id)
        )
    }
}

/// What the process manager knows about a process.
#[derive(Debug)]
pub struct ProcessDetails {
    /// It is `None` if the process already ended.
    pub handle: Option<OwnedHandle>,
    pub location: ProgramLocation,
    pub override_status: OverrideStatus,
}

service! {
    /// A session of `pm:dmnt`, for debuggers.
    DebugMonitor: "pm:dmnt"
}

impl DebugMonitor {
    /// Lets a process run that was started with [`LaunchFlags::START_SUSPENDED`] or that waits
    /// because of a hook.
    pub fn start_process(&self, process_id: u64) -> Result {
        call!(
            self,
            DebugMonitorInterfaceClient,
            DeprecatedDebugMonitorInterfaceClient,
            start_process(process_id)
        )
    }

    #[doc(alias = "GetProgramId")]
    pub fn program_id(&self, process_id: u64) -> Result<ProgramId> {
        call!(
            self,
            DebugMonitorInterfaceClient,
            DeprecatedDebugMonitorInterfaceClient,
            get_program_id(process_id)
        )
    }

    #[doc(alias = "GetProcessId")]
    pub fn process_id(&self, program_id: ProgramId) -> Result<u64> {
        call!(
            self,
            DebugMonitorInterfaceClient,
            DeprecatedDebugMonitorInterfaceClient,
            get_process_id(program_id)
        )
    }

    #[doc(alias = "GetApplicationProcessId")]
    pub fn application_process_id(&self) -> Result<u64> {
        call!(
            self,
            DebugMonitorInterfaceClient,
            DeprecatedDebugMonitorInterfaceClient,
            get_application_process_id()
        )
    }

    /// Returns an event that is signaled when the next application was created. That one waits for
    /// [`Self::start_process`].
    pub fn hook_to_create_application_process(&self) -> Result<KernelEvent> {
        event(call!(
            self,
            DebugMonitorInterfaceClient,
            DeprecatedDebugMonitorInterfaceClient,
            hook_to_create_application_process()
        )?)
    }

    /// Like [`Self::hook_to_create_application_process`], but for one program.
    pub fn hook_to_create_process(&self, program_id: ProgramId) -> Result<KernelEvent> {
        event(call!(
            self,
            DebugMonitorInterfaceClient,
            DeprecatedDebugMonitorInterfaceClient,
            hook_to_create_process(program_id)
        )?)
    }

    #[doc(alias = "AtmosphereGetProcessInfo")]
    pub fn process_info(&self, process_id: u64) -> Result<ProcessDetails> {
        let (handle, location, override_status) = call!(
            self,
            DebugMonitorInterfaceClient,
            DeprecatedDebugMonitorInterfaceClient,
            get_process_info(process_id)
        )?;
        Ok(ProcessDetails {
            handle,
            location,
            override_status,
        })
    }

    /// Returns how much of a resource a group of processes uses, and how much it may use.
    #[doc(alias = "AtmosphereGetCurrentLimitInfo")]
    pub fn current_limit_info(
        &self,
        group: ResourceLimitGroup,
        resource: LimitableResource,
    ) -> Result<(i64, i64)> {
        call!(
            self,
            DebugMonitorInterfaceClient,
            DeprecatedDebugMonitorInterfaceClient,
            get_current_limit_info(group, resource.0)
        )
    }
}

service! {
    /// A session of `pm:info`, which knows the programs of processes.
    Information: "pm:info"
}

impl Information {
    fn client(&self) -> InformationInterfaceClient<&Session> {
        (&self.session).into()
    }

    #[doc(alias = "GetProgramId")]
    pub fn program_id(&self, process_id: u64) -> Result<ProgramId> {
        self.client().get_program_id(process_id)
    }

    #[doc(alias = "GetProcessId")]
    pub fn process_id(&self, program_id: ProgramId) -> Result<u64> {
        self.client().get_process_id(program_id)
    }

    /// Returns whether the program started since the console did, even if it already ended.
    #[doc(alias = "HasLaunchedBootProgram")]
    pub fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        self.client().has_launched_boot_program(program_id)
    }

    #[doc(alias = "GetAppletResourceLimitCurrentValue")]
    pub fn applet_resource_limit_current_value(&self) -> Result<ResourceLimitValue> {
        self.client().get_applet_resource_limit_current_value()
    }

    #[doc(alias = "GetAppletResourceLimitPeakValue")]
    pub fn applet_resource_limit_peak_value(&self) -> Result<ResourceLimitValue> {
        self.client().get_applet_resource_limit_peak_value()
    }

    #[doc(alias = "GetProcessInfo")]
    pub fn process_info(&self, process_id: u64) -> Result<(ProgramLocation, OverrideStatus)> {
        self.client().get_process_info(process_id)
    }

    /// Returns whether a process is the homebrew loader.
    pub fn is_hbl_process_id(&self, process_id: u64) -> Result<bool> {
        let (_, status) = self.process_info(process_id)?;
        Ok(status.is_hbl())
    }

    pub fn is_hbl_program_id(&self, program_id: ProgramId) -> Result<bool> {
        self.is_hbl_process_id(self.process_id(program_id)?)
    }
}

service! {
    /// A session of `pm:bm`.
    BootModes: "pm:bm"
}

impl BootModes {
    fn client(&self) -> BootModeInterfaceClient<&Session> {
        (&self.session).into()
    }

    #[doc(alias = "GetBootMode")]
    pub fn boot_mode(&self) -> Result<BootMode> {
        self.client().get_boot_mode()
    }

    pub fn set_maintenance_boot(&self) -> Result {
        self.client().set_maintenance_boot()
    }
}
