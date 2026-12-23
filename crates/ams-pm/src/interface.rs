// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_sf::{OutArray, OutBuffer, OutCopyHandle, Result, interface};
use ams_sm::OverrideStatus;

use crate::{BootMode, ProcessEventInfo, ResourceLimitGroup, ResourceLimitValue};

interface! {
    /// `pm:bm`
    pub trait IBootModeInterface(0x96D0_1649) => BootModeInterfaceClient {
        [0] fn get_boot_mode(&self) -> Result<BootMode>;
        [1] fn set_maintenance_boot(&self);
        [2] fn get_unknown(&self) -> Result<u32>;
        [3] fn set_unknown(&self, value: u32) -> Result;
    }
}

interface! {
    /// `pm:dmnt` since 5.0.0.
    pub trait IDebugMonitorInterface(0x9391_F0EE) => DebugMonitorInterfaceClient {
        /// Returns the number of processes.
        [0] fn get_exception_process_id_list(&self, process_ids: OutArray<'_, u64>) -> Result<u32>;
        [1] fn start_process(&self, process_id: u64) -> Result;
        [2] fn get_process_id(&self, program_id: ProgramId) -> Result<u64>;
        [3] fn hook_to_create_process(&self, program_id: ProgramId) -> Result<OutCopyHandle>;
        [4] fn get_application_process_id(&self) -> Result<u64>;
        [5] fn hook_to_create_application_process(&self) -> Result<OutCopyHandle>;
        [6, V6_0_0..] fn clear_hook(&self, which: u32) -> Result;
        [7] fn get_program_id(&self, process_id: u64) -> Result<ProgramId>;
        #[doc(alias = "AtmosphereGetProcessInfo")]
        [65000] fn get_process_info(&self, process_id: u64)
            -> Result<(OutCopyHandle, ProgramLocation, OverrideStatus)>;
        /// Returns the current value and the limit.
        #[doc(alias = "AtmosphereGetCurrentLimitInfo")]
        [65001] fn get_current_limit_info(&self, group: ResourceLimitGroup, resource: u32)
            -> Result<(i64, i64)>;
    }
}

interface! {
    /// `pm:dmnt` before 5.0.0.
    pub trait IDeprecatedDebugMonitorInterface(0x9391_F0EE)
        => DeprecatedDebugMonitorInterfaceClient
    {
        [0] fn get_module_id_list(&self, output: OutBuffer<'_>, unused: u64) -> Result<u32>;
        /// Returns the number of processes.
        [1] fn get_exception_process_id_list(&self, process_ids: OutArray<'_, u64>) -> Result<u32>;
        [2] fn start_process(&self, process_id: u64) -> Result;
        [3] fn get_process_id(&self, program_id: ProgramId) -> Result<u64>;
        [4] fn hook_to_create_process(&self, program_id: ProgramId) -> Result<OutCopyHandle>;
        [5] fn get_application_process_id(&self) -> Result<u64>;
        [6] fn hook_to_create_application_process(&self) -> Result<OutCopyHandle>;
        [7] fn get_program_id(&self, process_id: u64) -> Result<ProgramId>;
        #[doc(alias = "AtmosphereGetProcessInfo")]
        [65000] fn get_process_info(&self, process_id: u64)
            -> Result<(OutCopyHandle, ProgramLocation, OverrideStatus)>;
        /// Returns the current value and the limit.
        #[doc(alias = "AtmosphereGetCurrentLimitInfo")]
        [65001] fn get_current_limit_info(&self, group: ResourceLimitGroup, resource: u32)
            -> Result<(i64, i64)>;
    }
}

interface! {
    /// `pm:info`
    pub trait IInformationInterface(0xF205_AA1F) => InformationInterfaceClient {
        [0] fn get_program_id(&self, process_id: u64) -> Result<ProgramId>;
        [1] fn get_applet_resource_limit_current_value(&self) -> Result<ResourceLimitValue>;
        [2] fn get_applet_resource_limit_peak_value(&self) -> Result<ResourceLimitValue>;
        #[doc(alias = "AtmosphereGetProcessId")]
        [65000] fn get_process_id(&self, program_id: ProgramId) -> Result<u64>;
        #[doc(alias = "AtmosphereHasLaunchedBootProgram")]
        [65001] fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool>;
        #[doc(alias = "AtmosphereGetProcessInfo")]
        [65002] fn get_process_info(&self, process_id: u64)
            -> Result<(ProgramLocation, OverrideStatus)>;
    }
}

interface! {
    /// `pm:shell` since 5.0.0.
    pub trait IShellInterface(0x387D_60C0) => ShellInterfaceClient {
        /// The flags are those of [`LaunchFlags::value`](crate::LaunchFlags::value).
        [0] fn launch_program(&self, location: ProgramLocation, flags: u32) -> Result<u64>;
        [1] fn terminate_process(&self, process_id: u64) -> Result;
        [2] fn terminate_program(&self, program_id: ProgramId) -> Result;
        [3] fn get_process_event_handle(&self) -> Result<OutCopyHandle>;
        [4] fn get_process_event_info(&self) -> Result<ProcessEventInfo>;
        [5] fn notify_boot_finished(&self);
        [6] fn get_application_process_id_for_shell(&self) -> Result<u64>;
        [7] fn boost_system_memory_resource_limit(&self, size: u64) -> Result;
        [8] fn boost_application_thread_resource_limit(&self) -> Result;
        [9, V8_0_0..] fn get_boot_finished_event_handle(&self) -> Result<OutCopyHandle>;
        [10] fn boost_system_thread_resource_limit(&self) -> Result;
        [12] fn get_process_id(&self, program_id: ProgramId) -> Result<u64>;
    }
}

interface! {
    /// `pm:shell` before 5.0.0.
    pub trait IDeprecatedShellInterface(0x387D_60C0) => DeprecatedShellInterfaceClient {
        /// The flags are those of [`LaunchFlags::value`](crate::LaunchFlags::value).
        [0] fn launch_program(&self, location: ProgramLocation, flags: u32) -> Result<u64>;
        [1] fn terminate_process(&self, process_id: u64) -> Result;
        [2] fn terminate_program(&self, program_id: ProgramId) -> Result;
        [3] fn get_process_event_handle(&self) -> Result<OutCopyHandle>;
        [4] fn get_process_event_info(&self) -> Result<ProcessEventInfo>;
        [5] fn cleanup_process(&self, process_id: u64) -> Result;
        [6] fn clear_exception_occurred(&self, process_id: u64) -> Result;
        [7] fn notify_boot_finished(&self);
        [8] fn get_application_process_id_for_shell(&self) -> Result<u64>;
        [9, V4_0_0..] fn boost_system_memory_resource_limit(&self, size: u64) -> Result;
        [10] fn boost_system_thread_resource_limit(&self) -> Result;
        [12] fn get_process_id(&self, program_id: ProgramId) -> Result<u64>;
    }
}
