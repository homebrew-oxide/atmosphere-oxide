// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_sf::{
    CopyHandle, InPointerBuffer, OutMoveHandle, OutPointerArray, OutStruct, Result, interface,
};
use ams_sm::OverrideStatus;

use crate::{CreateProcessFlags, ModuleInfo, PinId, ProgramAttributes, ProgramInfo};

interface! {
    /// `ldr:pm`, which only the process manager uses.
    pub trait IProcessManagerInterface(0x0151_8B8E) => ProcessManagerInterfaceClient {
        [0] fn create_process(
            &self,
            id: PinId,
            flags: CreateProcessFlags,
            resource_limit: CopyHandle,
            attributes: ProgramAttributes,
        ) -> Result<OutMoveHandle>;
        [1] fn get_program_info(
            &self,
            info: OutStruct<'_, ProgramInfo>,
            location: ProgramLocation,
            attributes: ProgramAttributes,
        ) -> Result;
        [2] fn pin_program(&self, location: ProgramLocation) -> Result<PinId>;
        [3] fn unpin_program(&self, id: PinId) -> Result;
        [4, V10_0_0..] fn set_enabled_program_verification(&self, is_enabled: bool) -> Result;
        #[doc(alias = "AtmosphereHasLaunchedBootProgram")]
        [65000] fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool>;
        #[doc(alias = "AtmosphereGetProgramInfo")]
        [65001] fn get_program_info_with_override(
            &self,
            info: OutStruct<'_, ProgramInfo>,
            location: ProgramLocation,
            attributes: ProgramAttributes,
        ) -> Result<OverrideStatus>;
        #[doc(alias = "AtmospherePinProgram")]
        [65002] fn pin_program_with_override(
            &self,
            location: ProgramLocation,
            override_status: OverrideStatus,
        ) -> Result<PinId>;
    }
}

interface! {
    /// `ldr:dmnt`, for debuggers.
    pub trait IDebugMonitorInterface(0xEE19_5D22) => DebugMonitorInterfaceClient {
        [0, ..=V10_2_0] fn set_program_argument_deprecated(
            &self,
            program_id: ProgramId,
            arguments: InPointerBuffer<'_>,
            size: u32,
        ) -> Result;
        [0, V11_0_0..] fn set_program_argument(
            &self,
            program_id: ProgramId,
            arguments: InPointerBuffer<'_>,
        ) -> Result;
        [1] fn flush_arguments(&self) -> Result;
        /// Returns the number of modules.
        [2] fn get_process_module_info(
            &self,
            modules: OutPointerArray<'_, ModuleInfo>,
            process_id: u64,
        ) -> Result<u32>;
        #[doc(alias = "AtmosphereHasLaunchedBootProgram")]
        [65000] fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool>;
    }
}

interface! {
    /// `ldr:shel`, for programs that start others.
    pub trait IShellInterface(0x3EE5_B554) => ShellInterfaceClient {
        [0, ..=V10_2_0] fn set_program_argument_deprecated(
            &self,
            program_id: ProgramId,
            arguments: InPointerBuffer<'_>,
            size: u32,
        ) -> Result;
        [0, V11_0_0..] fn set_program_argument(
            &self,
            program_id: ProgramId,
            arguments: InPointerBuffer<'_>,
        ) -> Result;
        [1] fn flush_arguments(&self) -> Result;
        /// Returns a session of a file system that has the files of the program from now on.
        #[doc(alias = "AtmosphereRegisterExternalCode")]
        [65000] fn register_external_code(&self, program_id: ProgramId) -> Result<OutMoveHandle>;
        #[doc(alias = "AtmosphereUnregisterExternalCode")]
        [65001] fn unregister_external_code(&self, program_id: ProgramId);
    }
}
