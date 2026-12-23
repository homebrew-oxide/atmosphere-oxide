// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_os::target_firmware;
use ams_results::{Result, svc};
use ams_sf::{Session, TargetFirmware};
use ams_sm::{OverrideStatus, ServiceManager, ServiceName};
use ams_svc_user::{Handle, OwnedHandle};
use bytemuck::Zeroable;

use crate::interface::{
    DebugMonitorInterfaceClient, ProcessManagerInterfaceClient, ShellInterfaceClient,
};
use crate::{CreateProcessFlags, ModuleInfo, PinId, ProgramAttributes, ProgramInfo};

macro_rules! service {
    ($name:ident: $service:literal, $client:ident) => {
        impl $name {
            pub fn open(services: &ServiceManager) -> Result<Self> {
                let session = services.get_service(ServiceName::new($service))?;
                Session::new(session).map(Self::from_session)
            }

            /// Uses a session of the service that is already open.
            pub fn from_session(session: Session) -> Self {
                Self {
                    client: session.into(),
                }
            }
        }
    };
}

/// A session of `ldr:pm`, which creates processes for the process manager.
#[derive(Debug)]
pub struct ProcessManager {
    client: ProcessManagerInterfaceClient<Session>,
}

service!(ProcessManager: "ldr:pm", ProcessManagerInterfaceClient);

impl ProcessManager {
    /// Creates a process for a pinned program and returns its handle.
    pub fn create_process(
        &self,
        id: PinId,
        flags: CreateProcessFlags,
        resource_limit: Handle,
        attributes: ProgramAttributes,
    ) -> Result<OwnedHandle> {
        self.client
            .create_process(id, flags, resource_limit, attributes)?
            .ok_or(svc::INVALID_HANDLE)
    }

    pub fn program_info(
        &self,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result<ProgramInfo> {
        let mut info = ProgramInfo::zeroed();
        self.client
            .get_program_info(&mut info, location, attributes)?;
        Ok(info)
    }

    /// Also returns what the user changes about the program.
    #[doc(alias = "AtmosphereGetProgramInfo")]
    pub fn program_info_with_override(
        &self,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result<(ProgramInfo, OverrideStatus)> {
        let mut info = ProgramInfo::zeroed();
        let status = self
            .client
            .get_program_info_with_override(&mut info, location, attributes)?;
        Ok((info, status))
    }

    pub fn pin_program(&self, location: ProgramLocation) -> Result<PinId> {
        self.client.pin_program(location)
    }

    #[doc(alias = "AtmospherePinProgram")]
    pub fn pin_program_with_override(
        &self,
        location: ProgramLocation,
        status: OverrideStatus,
    ) -> Result<PinId> {
        self.client.pin_program_with_override(location, status)
    }

    pub fn unpin_program(&self, id: PinId) -> Result {
        self.client.unpin_program(id)
    }

    /// Only exists since 10.0.0.
    pub fn set_enabled_program_verification(&self, is_enabled: bool) -> Result {
        self.client.set_enabled_program_verification(is_enabled)
    }

    /// Returns whether the loader created a process for the program before.
    #[doc(alias = "HasLaunchedBootProgram")]
    pub fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        self.client.has_launched_boot_program(program_id)
    }
}

/// The command changed in 11.0.0, but both services have the same ones.
macro_rules! argument_functions {
    () => {
        /// Sets the arguments for the next start of a program.
        pub fn set_program_argument(&self, program_id: ProgramId, arguments: &[u8]) -> Result {
            if target_firmware() >= TargetFirmware::V11_0_0 {
                return self.client.set_program_argument(program_id, arguments);
            }
            let size = arguments.len() as u32;
            self.client
                .set_program_argument_deprecated(program_id, arguments, size)
        }

        /// Forgets the arguments of all programs.
        pub fn flush_arguments(&self) -> Result {
            self.client.flush_arguments()
        }
    };
}

/// A session of `ldr:shel`, which sets the arguments of programs.
#[derive(Debug)]
pub struct Shell {
    client: ShellInterfaceClient<Session>,
}

service!(Shell: "ldr:shel", ShellInterfaceClient);

impl Shell {
    argument_functions!();

    /// Lets the caller provide the files of a program.
    ///
    /// Returns the end of a session on which the caller serves the file system `IFileSystem`.
    #[doc(alias = "AtmosphereRegisterExternalCode")]
    pub fn register_external_code(&self, program_id: ProgramId) -> Result<OwnedHandle> {
        self.client
            .register_external_code(program_id)?
            .ok_or(svc::INVALID_HANDLE)
    }

    #[doc(alias = "AtmosphereUnregisterExternalCode")]
    pub fn unregister_external_code(&self, program_id: ProgramId) -> Result {
        self.client.unregister_external_code(program_id)
    }
}

/// A session of `ldr:dmnt`, for debuggers.
#[derive(Debug)]
pub struct DebugMonitor {
    client: DebugMonitorInterfaceClient<Session>,
}

service!(DebugMonitor: "ldr:dmnt", DebugMonitorInterfaceClient);

impl DebugMonitor {
    argument_functions!();

    /// Writes the modules of a process and returns their number.
    #[doc(alias = "GetProcessModuleInfo")]
    pub fn process_modules(&self, modules: &mut [ModuleInfo], process_id: u64) -> Result<usize> {
        let count = self.client.get_process_module_info(modules, process_id)?;
        Ok((count as usize).min(modules.len()))
    }

    #[doc(alias = "ldrDmntAtmosphereHasLaunchedBootProgram")]
    pub fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        self.client.has_launched_boot_program(program_id)
    }
}
